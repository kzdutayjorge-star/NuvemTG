<p align="center"><img src="screenshots/icon.png" width="120" alt="NuvemTG icon"></p>

# NuvemTG

Free up space on your PC by keeping your files in your own Telegram account.

NuvemTG sends files to your Telegram **Saved Messages** and brings them back when you need them. Large files are split into 1.9 GB parts and joined again on download. It is a single lightweight `.exe` written in Rust, with nothing to install.

![Dashboard](screenshots/dashboard.png)

![My files](screenshots/files.png)

## Features

- Upload any file, of any size (split automatically into 1.9 GB parts)
- Upload whole folders, or drag files and folders onto the window
- Download and rebuild the original file with one click
- Integrity check: each part gets a SHA-256 fingerprint on upload, checked again on download
- Tries again by itself when the connection drops, instead of starting over
- Optional "Delete from PC after upload", applied only after Telegram confirms the exact file size
- Dashboard with space stored, space freed and file types
- Search, filter by type and sort
- Progress bar with speed and time left, and a Cancel button
- Login with phone number, code and two-step password
- English and Portuguese (switch at the bottom of the side menu)
- Your login is saved only on your computer. There is no server in the middle

## Download

Get `NuvemTG.exe` from the [Releases](../../releases) page. Windows 10 or 11, 64-bit.

Windows may show an "unknown app" warning because the file is not digitally signed.

## Setup

Telegram requires an API ID and an API HASH from every app.

1. Sign in at <https://my.telegram.org> with your phone number.
2. Open **API development tools** and create an app (any name).
3. Copy the `api_id` and the `api_hash`.

The app asks for both the first time it opens. To skip that screen, create a file named `api.txt` next to `NuvemTG.exe`:

```
1234567
your_api_hash_here
```

Never commit your real `api.txt`. It is already listed in `.gitignore`.

## Important

- This is an early version. Test it first with files you have a copy of.
- Telegram does not promise to keep files forever. If your account is banned or deleted, the files are gone. Do not keep the only copy of something you cannot lose there.
- Do not manually delete the messages tagged `#nuvemtg` in Saved Messages, or the file becomes incomplete.
- Use it within Telegram's Terms of Service.

## Build from source

Install Rust from <https://rustup.rs>, then:

```
cargo build --release
```

The program is created at `target/release/nuvemtg.exe`.

To ship a single `.exe` with the keys built in, fill in `API_ID` and `API_HASH` at the top of `src/main.rs` before building. Keep in mind that anyone who has the `.exe` can read them.
