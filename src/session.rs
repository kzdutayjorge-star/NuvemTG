//! Stores the Telegram login in a local file (only on this computer).
use std::fmt;
use std::net::{SocketAddrV4, SocketAddrV6};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use grammers_session::types::{ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::{BoxFuture, Session, SessionData};
use serde_json::{json, Value};

#[derive(Debug)]
pub struct SessErr;

impl std::error::Error for SessErr {}

impl fmt::Display for SessErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "could not access the session")
    }
}

pub struct FileSession {
    data: Mutex<SessionData>,
    path: PathBuf,
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<[u8; 256]> {
    if s.len() != 512 {
        return None;
    }
    let mut out = [0u8; 256];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

impl FileSession {
    pub fn load(path: PathBuf) -> Self {
        let mut data = SessionData::default();
        if let Some(v) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        {
            if let Some(dc) = v["home_dc"].as_i64() {
                data.home_dc = dc as i32;
            }
            for d in v["dcs"].as_array().cloned().unwrap_or_default() {
                let (Some(id), Some(ipv4), Some(ipv6)) = (
                    d["id"].as_i64(),
                    d["ipv4"].as_str().and_then(|s| s.parse::<SocketAddrV4>().ok()),
                    d["ipv6"].as_str().and_then(|s| s.parse::<SocketAddrV6>().ok()),
                ) else {
                    continue;
                };
                let auth_key = d["key"].as_str().and_then(from_hex);
                data.dc_options.insert(id as i32, DcOption { id: id as i32, ipv4, ipv6, auth_key });
            }
        }
        Self { data: Mutex::new(data), path }
    }

    fn data(&self) -> Result<MutexGuard<'_, SessionData>, SessErr> {
        self.data.lock().map_err(|_| SessErr)
    }

    fn save(&self, data: &SessionData) {
        let dcs: Vec<Value> = data
            .dc_options
            .values()
            .map(|d| {
                json!({
                    "id": d.id,
                    "ipv4": d.ipv4.to_string(),
                    "ipv6": d.ipv6.to_string(),
                    "key": d.auth_key.as_ref().map(|k| to_hex(k)),
                })
            })
            .collect();
        let v = json!({ "home_dc": data.home_dc, "dcs": dcs });
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&self.path, v.to_string());
    }
}

impl Session for FileSession {
    type Error = SessErr;

    fn home_dc_id(&self) -> Result<i32, SessErr> {
        Ok(self.data()?.home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), SessErr>> {
        Box::pin(async move {
            let mut data = self.data()?;
            data.home_dc = dc_id;
            self.save(&data);
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, SessErr> {
        Ok(self.data()?.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), SessErr>> {
        let dc_option = dc_option.clone();
        Box::pin(async move {
            let mut data = self.data()?;
            data.dc_options.insert(dc_option.id, dc_option);
            self.save(&data);
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, SessErr>> {
        Box::pin(async move { Ok(self.data()?.peer_infos.get(&peer).cloned()) })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), SessErr>> {
        Box::pin(async move {
            self.data()?
                .peer_infos
                .entry(peer.id())
                .or_insert_with(|| peer.clone())
                .extend_info(&peer);
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, SessErr>> {
        Box::pin(async move { Ok(self.data()?.updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), SessErr>> {
        Box::pin(async move {
            let mut data = self.data()?;
            match update {
                UpdateState::All(updates_state) => data.updates_state = updates_state,
                UpdateState::Primary { pts, date, seq } => {
                    data.updates_state.pts = pts;
                    data.updates_state.date = date;
                    data.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => data.updates_state.qts = qts,
                UpdateState::Channel { id, pts } => {
                    data.updates_state.channels.retain(|c| c.id != id);
                    data.updates_state.channels.push(ChannelState { id, pts });
                }
            }
            Ok(())
        })
    }
}
