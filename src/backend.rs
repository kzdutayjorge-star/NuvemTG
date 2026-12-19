//! Everything that talks to Telegram. Runs on its own thread.
use std::collections::BTreeMap;
use std::io::{self, SeekFrom};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use grammers_client::client::{LoginToken, PasswordToken};
use grammers_client::media::Media;
use grammers_client::message::InputMessage;
use grammers_client::session::types::PeerRef;
use grammers_client::{tl, Client, SenderPool, SignInError};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, ReadBuf};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::lang::{pt, t};
use crate::session::FileSession;
use crate::{data_dir, MARK, PART_SIZE};

#[derive(Clone)]
#[allow(dead_code)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub total: u32,
    pub parts: BTreeMap<u32, i32>,
    /// SHA-256 of each part, when the file was uploaded with one.
    pub hashes: BTreeMap<u32, String>,
    pub date: i64,
    pub complete: bool,
}

pub enum Cmd {
    Connect { api_id: i32, api_hash: String },
    SendCode(String),
    SignIn(String),
    Password(String),
    Logout,
    List,
    /// items = (file on disk, name shown in the cloud); dirs = folders to clean up when empty
    Upload { items: Vec<(PathBuf, String)>, dirs: Vec<PathBuf>, delete_after: bool },
    Download { entry: Entry, dest: PathBuf },
    Delete(Entry),
}

pub enum Ev {
    NeedLogin,
    LoggedIn,
    ConnectFailed(String),
    CodeSent,
    NeedPassword,
    AuthError(String),
    BadApi,
    Files(Vec<Entry>),
    ListFailed(String),
    UploadDone { skipped: Vec<String>, freed: u64 },
    DownloadDone(PathBuf),
    /// None = cancelled by the user
    TransferFailed { error: Option<String>, freed: u64 },
    Error(String),
}

#[derive(Clone)]
pub struct Progress {
    pub label: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Default)]
pub struct Shared {
    pub progress: Mutex<Option<Progress>>,
    pub cancel: AtomicBool,
}

impl Shared {
    fn set(&self, label: &str, done: u64, total: u64) {
        if let Ok(mut p) = self.progress.lock() {
            *p = Some(Progress { label: label.to_string(), done, total });
        }
    }
}

type Res<T> = Result<T, String>;

pub fn friendly(e: impl std::fmt::Display) -> String {
    let s = e.to_string();
    let up = s.to_uppercase();
    if up.contains("FLOOD") {
        let secs: String = up
            .split("FLOOD")
            .nth(1)
            .unwrap_or("")
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        return if secs.is_empty() {
            t("Telegram asked you to wait a little before trying again.").into()
        } else if pt() {
            format!("O Telegram pediu para esperar {secs} segundos antes de tentar de novo.")
        } else {
            format!("Telegram asked you to wait {secs} seconds before trying again.")
        };
    }
    for (code, msg) in [
        ("PHONE_NUMBER_INVALID", "Invalid number. Include the country code, e.g. +1 555 123 4567."),
        ("PHONE_NUMBER_BANNED", "This number is banned from Telegram."),
        ("PHONE_CODE_INVALID", "Wrong code."),
        ("PHONE_CODE_EXPIRED", "The code expired. Request a new one."),
        ("PASSWORD_HASH_INVALID", "Wrong password."),
        ("API_ID_INVALID", "API ID or API HASH is invalid."),
        ("AUTH_KEY_UNREGISTERED", "Your login expired. Sign in again."),
        ("FILE_PARTS_INVALID", "Telegram rejected the file. Try again."),
    ] {
        if up.contains(code) {
            return t(msg).into();
        }
    }
    if is_network(&s) {
        return t("No connection to Telegram. Check your internet.").into();
    }
    s
}

/// True for errors that usually go away by themselves (connection drops).
fn is_network(raw: &str) -> bool {
    let low = raw.to_lowercase();
    [
        "connection", "conexão", "timed out", "timeout", "network", "dns", "read error", "io error", "dropped",
        "reset", "broken pipe", "unreachable", "eof", "closed",
    ]
    .iter()
    .any(|k| low.contains(k))
}

/// How many times each part is tried before giving up.
const TRIES: u32 = 6;

fn hex(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn me() -> PeerRef {
    PeerRef::from(tl::types::InputPeerSelf {})
}

/// Reads only a slice of the file and reports progress as it goes.
struct PartReader {
    inner: tokio::io::Take<tokio::fs::File>,
    base: u64,
    read: u64,
    total: u64,
    label: String,
    shared: Arc<Shared>,
    hasher: Sha256,
}

impl AsyncRead for PartReader {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.shared.cancel.load(Ordering::Relaxed) {
            return Poll::Ready(Err(io::Error::other("cancelled")));
        }
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &r {
            let new = buf.filled()[before..].to_vec();
            self.hasher.update(&new);
            self.read += new.len() as u64;
            self.shared.set(&self.label, self.base + self.read, self.total);
        }
        r
    }
}

struct Tg {
    client: Option<Client>,
    api_id: i32,
    api_hash: String,
    login: Option<LoginToken>,
    password: Option<PasswordToken>,
    shared: Arc<Shared>,
}

impl Tg {
    fn client(&self) -> Res<Client> {
        self.client.clone().ok_or_else(|| t("App not configured.").to_string())
    }

    async fn connect(&mut self, api_id: i32, api_hash: String) -> Res<bool> {
        if let Some(old) = self.client.take() {
            old.disconnect();
        }
        self.api_id = api_id;
        self.api_hash = api_hash;
        // Keeps logins made by older versions, which used a different file name.
        let path = data_dir().join("session.json");
        let old = data_dir().join("sessao.json");
        if !path.exists() && old.exists() {
            let _ = std::fs::rename(&old, &path);
        }
        let session = Arc::new(FileSession::load(path));
        let SenderPool { runner, handle, .. } = SenderPool::new(session, api_id);
        let client = Client::new(handle);
        tokio::spawn(runner.run());
        let authorized = client.is_authorized().await.map_err(friendly)?;
        self.client = Some(client);
        Ok(authorized)
    }

    async fn send_code(&mut self, phone: &str) -> Res<()> {
        let token = self.client()?.request_login_code(phone, &self.api_hash).await.map_err(friendly)?;
        self.login = Some(token);
        Ok(())
    }

    /// Ok(true) = two-step password required
    async fn sign_in(&mut self, code: &str) -> Res<bool> {
        let token = self.login.as_ref().ok_or_else(|| t("Request the code first.").to_string())?;
        match self.client()?.sign_in(token, code).await {
            Ok(_) => Ok(false),
            Err(SignInError::PasswordRequired(t)) => {
                self.password = Some(t);
                Ok(true)
            }
            Err(SignInError::InvalidCode) => Err(t("Wrong code.").into()),
            Err(SignInError::SignUpRequired { .. }) => {
                Err(t("This number has no Telegram account yet. Create one in the Telegram app first.").into())
            }
            Err(e) => Err(friendly(e)),
        }
    }

    async fn check_password(&mut self, password: &str) -> Res<()> {
        let token = self.password.take().ok_or_else(|| t("Request the code again.").to_string())?;
        match self.client()?.check_password(token, password).await {
            Ok(_) => Ok(()),
            Err(SignInError::InvalidPassword(token)) => {
                self.password = Some(token);
                Err(t("Wrong password.").into())
            }
            Err(e) => Err(format!("{} {}", friendly(e), t("Click Use another number and try again."))),
        }
    }

    async fn logout(&mut self) {
        if let Some(c) = self.client.take() {
            let _ = c.sign_out().await;
            c.disconnect();
        }
        let _ = std::fs::remove_file(data_dir().join("session.json"));
        let _ = self.connect(self.api_id, self.api_hash.clone()).await;
    }

    async fn list(&self) -> Res<Vec<Entry>> {
        let client = self.client()?;
        let mut files: BTreeMap<String, Entry> = BTreeMap::new();
        let mut it = client
            .search_messages(me())
            .filter(tl::enums::MessagesFilter::InputMessagesFilterDocument);
        while let Some(m) = it.next().await.map_err(friendly)? {
            let Some(rest) = m.text().strip_prefix(MARK) else { continue };
            let Ok(meta) = serde_json::from_str::<Value>(rest.trim()) else { continue };
            let (Some(id), Some(part)) = (meta["id"].as_str(), meta["part"].as_u64()) else { continue };
            let date = m.date().as_second();
            let e = files.entry(id.to_string()).or_insert_with(|| Entry {
                id: id.to_string(),
                name: meta["name"].as_str().unwrap_or("file").to_string(),
                size: meta["size"].as_u64().unwrap_or(0),
                total: meta["total"].as_u64().unwrap_or(1) as u32,
                parts: BTreeMap::new(),
                hashes: BTreeMap::new(),
                date,
                complete: false,
            });
            e.parts.insert(part as u32, m.id());
            match meta["sha"].as_str() {
                Some(h) => e.hashes.insert(part as u32, h.to_string()),
                None => e.hashes.remove(&(part as u32)),
            };
            e.date = e.date.max(date);
        }
        let mut out: Vec<Entry> = files.into_values().collect();
        for e in &mut out {
            e.complete = e.total > 0 && (1..=e.total).all(|i| e.parts.contains_key(&i));
        }
        out.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(out)
    }

    fn cancelled(&self) -> bool {
        self.shared.cancel.load(Ordering::Relaxed)
    }

    /// Decides whether a failed part should be tried again, and waits before the next try.
    async fn wait_retry(&self, raw: &str, attempt: u32, done: u64, total: u64) -> bool {
        if self.cancelled() || attempt >= TRIES || !is_network(raw) {
            return false;
        }
        let label = if pt() {
            format!("Conexão caiu. Tentando de novo ({}/{TRIES})...", attempt + 1)
        } else {
            format!("Connection lost. Trying again ({}/{TRIES})...", attempt + 1)
        };
        self.shared.set(&label, done, total);
        let secs = [5u64, 10, 20, 40, 60][(attempt as usize - 1).min(4)];
        for _ in 0..secs * 5 {
            if self.cancelled() {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        true
    }

    /// Sends one part. Returns (message id, size confirmed by Telegram). Errors are raw.
    #[allow(clippy::too_many_arguments)]
    async fn send_part(
        &self,
        client: &Client,
        path: &PathBuf,
        start: u64,
        len: u64,
        size: u64,
        label: &str,
        part_name: String,
        mut meta: Value,
    ) -> Res<(i32, u64)> {
        let mut file = tokio::fs::File::open(path).await.map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(start)).await.map_err(|e| e.to_string())?;
        let mut reader = PartReader {
            inner: file.take(len),
            base: start,
            read: 0,
            total: size,
            label: label.to_string(),
            shared: self.shared.clone(),
            hasher: Sha256::new(),
        };
        let uploaded = client.upload_stream(&mut reader, len as usize, part_name).await.map_err(|e| e.to_string())?;
        if reader.read != len {
            return Err(if pt() { "O arquivo mudou durante o envio." } else { "The file changed during the upload." }.into());
        }
        meta["sha"] = json!(hex(reader.hasher));
        let caption = format!("{MARK}\n{meta}");
        let msg = client
            .send_message(me(), InputMessage::new().text(caption).document(uploaded))
            .await
            .map_err(|e| e.to_string())?;
        let confirmed = match msg.media() {
            Some(Media::Document(d)) => d.size().unwrap_or(0) as u64,
            _ => 0,
        };
        Ok((msg.id(), confirmed))
    }

    async fn upload_one(&self, path: &PathBuf, name: &str, label: &str, sent: &mut Vec<i32>) -> Res<u64> {
        let client = self.client()?;
        let size = tokio::fs::metadata(path).await.map_err(|e| e.to_string())?.len();
        let total = size.div_ceil(PART_SIZE).max(1);
        let id = format!("{:012x}", rand_id());
        let flat = name.replace('/', "_");
        let mut confirmed = 0u64;
        self.shared.set(label, 0, size);
        for i in 0..total {
            let start = i * PART_SIZE;
            let len = PART_SIZE.min(size - start);
            let part_name = if total == 1 { flat.clone() } else { format!("{flat}.part{:03}", i + 1) };
            let meta = json!({"id": id, "name": name, "part": i + 1, "total": total, "size": size});
            let mut attempt = 0;
            let (msg_id, got) = loop {
                attempt += 1;
                match self.send_part(&client, path, start, len, size, label, part_name.clone(), meta.clone()).await {
                    Ok(r) => break r,
                    Err(e) => {
                        if !self.wait_retry(&e, attempt, start, size).await {
                            return Err(friendly(e));
                        }
                    }
                }
            };
            sent.push(msg_id);
            confirmed += got;
        }
        if confirmed != size {
            return Err(t("Telegram did not confirm the file size. Try again.").into());
        }
        Ok(size)
    }

    /// Returns (skipped, bytes deleted from the PC, error)
    async fn upload(
        &self,
        items: Vec<(PathBuf, String)>,
        dirs: Vec<PathBuf>,
        delete_after: bool,
    ) -> (Vec<String>, u64, Option<String>) {
        let mut skipped = Vec::new();
        let mut freed = 0u64;
        let mut error = None;
        let count = items.len();
        for (idx, (path, name)) in items.iter().enumerate() {
            let before = std::fs::metadata(path).ok();
            let size = before.as_ref().map(|m| m.len()).unwrap_or(0);
            if size == 0 {
                skipped.push(name.clone());
                continue;
            }
            let verb = if pt() { "Enviando" } else { "Uploading" };
            let label =
                if count > 1 { format!("{verb} {name}  ({}/{count})", idx + 1) } else { format!("{verb} {name}") };
            let mut sent = Vec::new();
            match self.upload_one(path, name, &label, &mut sent).await {
                Ok(done) => {
                    // Only deletes from the PC if Telegram confirmed the exact size
                    // and the file was not changed while it was being sent.
                    let after = std::fs::metadata(path).ok();
                    let same = match (&before, &after) {
                        (Some(b), Some(a)) => a.len() == done && b.modified().ok() == a.modified().ok(),
                        _ => false,
                    };
                    if delete_after && same && std::fs::remove_file(path).is_ok() {
                        freed += done;
                    }
                }
                Err(e) => {
                    if !sent.is_empty() {
                        if let Ok(c) = self.client() {
                            let _ = c.delete_messages(me(), &sent).await;
                        }
                    }
                    error = Some(e);
                    break;
                }
            }
        }
        if delete_after {
            // remove_dir only works on empty folders, so nothing that was not sent is lost
            for d in &dirs {
                let _ = std::fs::remove_dir(d);
            }
        }
        (skipped, freed, error)
    }

    /// Downloads one part to the current position of `out`. Returns (bytes, sha256). Errors are raw.
    async fn download_part(
        &self,
        client: &Client,
        media: &Media,
        out: &mut tokio::fs::File,
        label: &str,
        start: u64,
        total: u64,
    ) -> Res<(u64, String)> {
        let mut hasher = Sha256::new();
        let mut n = 0u64;
        self.shared.set(label, start, total);
        let mut it = client.iter_download(media);
        while let Some(chunk) = it.next().await.map_err(|e| e.to_string())? {
            if self.cancelled() {
                return Err("cancelled".into());
            }
            out.write_all(&chunk).await.map_err(|e| e.to_string())?;
            hasher.update(&chunk);
            n += chunk.len() as u64;
            self.shared.set(label, start + n, total);
        }
        Ok((n, hex(hasher)))
    }

    async fn download(&self, entry: &Entry, dest: &PathBuf) -> Res<()> {
        if !entry.complete {
            return Err(t("This file is incomplete in the cloud (parts are missing).").into());
        }
        let client = self.client()?;
        let ids: Vec<i32> = (1..=entry.total).map(|i| entry.parts[&i]).collect();
        let msgs = client.get_messages_by_id(me(), &ids).await.map_err(friendly)?;
        let label = format!("{} {}", if pt() { "Baixando" } else { "Downloading" }, entry.name);
        let tmp = PathBuf::from(format!("{}.downloading", dest.display()));
        self.shared.set(&label, 0, entry.size);
        let result: Res<()> = async {
            let mut out = tokio::fs::File::create(&tmp).await.map_err(|e| e.to_string())?;
            let mut done = 0u64;
            for (idx, m) in msgs.into_iter().enumerate() {
                let part = idx as u32 + 1;
                let media = m
                    .and_then(|m| m.media())
                    .ok_or_else(|| t("One of the parts no longer exists on Telegram.").to_string())?;
                let mut attempt = 0;
                let (n, sha) = loop {
                    attempt += 1;
                    match self.download_part(&client, &media, &mut out, &label, done, entry.size).await {
                        Ok(r) => break r,
                        Err(e) => {
                            if !self.wait_retry(&e, attempt, done, entry.size).await {
                                return Err(friendly(e));
                            }
                            // throws away the half-written part and starts it again
                            out.set_len(done).await.map_err(|e| e.to_string())?;
                            out.seek(SeekFrom::Start(done)).await.map_err(|e| e.to_string())?;
                        }
                    }
                };
                if entry.hashes.get(&part).is_some_and(|h| *h != sha) {
                    return Err(t("The downloaded file does not match the original (integrity check failed). Try again.").into());
                }
                done += n;
            }
            out.flush().await.map_err(|e| e.to_string())?;
            drop(out);
            if done != entry.size {
                return Err(t("The download size does not match the original. Try again.").into());
            }
            tokio::fs::rename(&tmp, dest).await.map_err(|e| e.to_string())
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        result
    }

    async fn delete(&self, entry: &Entry) -> Res<()> {
        let ids: Vec<i32> = entry.parts.values().copied().collect();
        self.client()?.delete_messages(me(), &ids).await.map_err(friendly)?;
        Ok(())
    }
}

fn rand_id() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut h = RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish() & 0xFFFF_FFFF_FFFF
}

pub fn spawn(mut rx: UnboundedReceiver<Cmd>, tx: Sender<Ev>, shared: Arc<Shared>, ctx: eframe::egui::Context) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async move {
            let mut tg = Tg {
                client: None,
                api_id: 0,
                api_hash: String::new(),
                login: None,
                password: None,
                shared: shared.clone(),
            };
            while let Some(cmd) = rx.recv().await {
                let ev = match cmd {
                    Cmd::Connect { api_id, api_hash } => match tg.connect(api_id, api_hash).await {
                        Ok(true) => Ev::LoggedIn,
                        Ok(false) => Ev::NeedLogin,
                        Err(e) => Ev::ConnectFailed(e),
                    },
                    Cmd::SendCode(phone) => match tg.send_code(&phone).await {
                        Ok(()) => Ev::CodeSent,
                        Err(e) if e.starts_with("API ID") => Ev::BadApi,
                        Err(e) => Ev::AuthError(e),
                    },
                    Cmd::SignIn(code) => match tg.sign_in(&code).await {
                        Ok(false) => Ev::LoggedIn,
                        Ok(true) => Ev::NeedPassword,
                        Err(e) => Ev::AuthError(e),
                    },
                    Cmd::Password(pw) => match tg.check_password(&pw).await {
                        Ok(()) => Ev::LoggedIn,
                        Err(e) => Ev::AuthError(e),
                    },
                    Cmd::Logout => {
                        tg.logout().await;
                        Ev::NeedLogin
                    }
                    Cmd::List => match tg.list().await {
                        Ok(f) => Ev::Files(f),
                        Err(e) => Ev::ListFailed(e),
                    },
                    Cmd::Upload { items, dirs, delete_after } => {
                        shared.cancel.store(false, Ordering::Relaxed);
                        let (skipped, freed, err) = tg.upload(items, dirs, delete_after).await;
                        match err {
                            None => Ev::UploadDone { skipped, freed },
                            Some(e) => Ev::TransferFailed {
                                error: (!shared.cancel.load(Ordering::Relaxed)).then_some(e),
                                freed,
                            },
                        }
                    }
                    Cmd::Download { entry, dest } => {
                        shared.cancel.store(false, Ordering::Relaxed);
                        match tg.download(&entry, &dest).await {
                            Ok(()) => Ev::DownloadDone(dest),
                            Err(e) => Ev::TransferFailed {
                                error: (!shared.cancel.load(Ordering::Relaxed)).then_some(e),
                                freed: 0,
                            },
                        }
                    }
                    Cmd::Delete(entry) => match tg.delete(&entry).await {
                        Ok(()) => match tg.list().await {
                            Ok(f) => Ev::Files(f),
                            Err(e) => Ev::ListFailed(e),
                        },
                        Err(e) => Ev::Error(e),
                    },
                };
                if tx.send(ev).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Splits a file into parts with PartReader and checks that joining them gives the original.
    #[tokio::test]
    async fn parts_join_into_original() {
        let dir = std::env::temp_dir().join(format!("nuvemtg_test_{}", rand_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("source.bin");
        let data: Vec<u8> = (0..1_000_003u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let part = 300_000u64;
        let size = data.len() as u64;
        let total = size.div_ceil(part);
        assert_eq!(total, 4);
        let shared = Arc::new(Shared::default());
        let mut joined = Vec::new();
        for i in 0..total {
            let start = i * part;
            let len = part.min(size - start);
            let mut file = tokio::fs::File::open(&path).await.unwrap();
            file.seek(SeekFrom::Start(start)).await.unwrap();
            let mut r = PartReader { inner: file.take(len), base: start, read: 0, total: size, label: "t".into(), shared: shared.clone(), hasher: Sha256::new() };
            let mut buf = Vec::new();
            r.read_to_end(&mut buf).await.unwrap();
            assert_eq!(buf.len() as u64, len);
            // the fingerprint of each part matches a fingerprint of the same bytes taken separately
            let mut direct = Sha256::new();
            direct.update(&data[start as usize..(start + len) as usize]);
            assert_eq!(hex(r.hasher), hex(direct));
            joined.extend(buf);
        }
        assert_eq!(joined, data);
        let p = shared.progress.lock().unwrap().clone().unwrap();
        assert_eq!((p.done, p.total), (size, size));
        // cancelling stops the read
        shared.cancel.store(true, Ordering::Relaxed);
        let file = tokio::fs::File::open(&path).await.unwrap();
        let mut r = PartReader { inner: file.take(10), base: 0, read: 0, total: size, label: "t".into(), shared: shared.clone(), hasher: Sha256::new() };
        assert!(r.read_to_end(&mut Vec::new()).await.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn session_saves_and_loads() {
        use grammers_session::Session;
        let path = std::env::temp_dir().join(format!("nuvemtg_session_{}.json", rand_id()));
        let s = FileSession::load(path.clone());
        let mut dc = s.dc_option(2).unwrap().unwrap();
        dc.auth_key = Some([7u8; 256]);
        s.set_dc_option(&dc).await.unwrap();
        s.set_home_dc_id(2).await.unwrap();
        let again = FileSession::load(path.clone());
        assert_eq!(again.home_dc_id().unwrap(), 2);
        assert_eq!(again.dc_option(2).unwrap().unwrap(), dc);
        assert!(again.dc_option(1).unwrap().unwrap().auth_key.is_none());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn fingerprint_is_sha256() {
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(hex(h), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn only_connection_errors_are_retried() {
        assert!(is_network("read error, IO failed: connection reset by peer"));
        assert!(is_network("request timed out"));
        assert!(!is_network("rpc error 400: FILE_PARTS_INVALID"));
        assert!(!is_network("rpc error 420: FLOOD_WAIT_31"));
    }

    #[test]
    fn portuguese_has_every_error_text() {
        for en in ["Wrong code.", "Wrong password.", "No connection to Telegram. Check your internet."] {
            assert!(crate::lang::lookup(en).is_some(), "{en}");
        }
    }

    #[test]
    fn friendly_errors() {
        assert!(friendly("rpc error 420: FLOOD_WAIT_31").contains("31 seconds"));
        assert_eq!(friendly("rpc error 400: PHONE_CODE_INVALID"), "Wrong code.");
    }
}
