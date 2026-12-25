//! Dropbox (API v2, upload sessions). The app has a folder of its own and
//! sees nothing else.

use std::path::Path;

use serde_json::{Value, json};
use ureq::SendBody;

use crate::http::{Answer, Step, Upload, refused};
use crate::{Addresses, Client, Control, ShareError};

pub(crate) const ASK: &[(&str, &str)] = &[
    ("token_access_type", "offline"),
    ("scope", "files.content.write sharing.write"),
];

pub(crate) fn addresses() -> Addresses {
    Addresses {
        sign_in: "https://www.dropbox.com/oauth2/authorize".into(),
        token: "https://api.dropboxapi.com/oauth2/token".into(),
        api: "https://api.dropboxapi.com/2".into(),
        upload: "https://content.dropboxapi.com/2".into(),
    }
}

pub(crate) fn send(
    client: &Client,
    token: &str,
    file: &Path,
    name: &str,
    control: &Control,
) -> Result<String, ShareError> {
    let mut upload = Upload::new(file, control)?;
    let size = upload.size;
    // It lasts four hours.
    let access = std::cell::RefCell::new(client.access(token)?);
    let call = |what: &str, argument: &Value, length: u64, body: SendBody<'_>| -> Result<Answer, ShareError> {
        client.http.send(
            "POST",
            &format!("{}/files/upload_session/{what}", client.at.upload),
            &[
                ("Authorization", &format!("Bearer {}", access.borrow())),
                ("Dropbox-API-Arg", &ascii(argument)),
                ("Content-Type", "application/octet-stream"),
                ("Content-Length", &length.to_string()),
            ],
            body,
        )
    };
    let begun = call("start", &json!({ "close": false }), 0, SendBody::none())?;
    let begun_json = begun.json();
    let session = match begun_json["session_id"].as_str() {
        Some(session) if begun.ok() => session,
        _ => return Err(no(&begun)),
    };
    // Where the last part went, to ask again after a broken connection.
    let last = std::cell::Cell::new(0);
    let append = |at: u64, length: u64, body: SendBody<'_>| {
        let cursor = json!({ "cursor": { "session_id": session, "offset": at } });
        let answer = call("append_v2", &cursor, length, body)?;
        // It may have more than we think: the answer to a part was lost.
        let correct = &answer.json()["error"]["correct_offset"];
        if answer.ok() {
            last.set(at + length);
            Ok(Step::At(at + length))
        } else if let Some(correct) = correct.as_u64() {
            last.set(correct);
            Ok(Step::At(correct))
        } else if answer.status == 401 {
            *access.borrow_mut() = client.access(token)?;
            Ok(Step::At(at))
        } else if answer.is_passing() {
            Ok(Step::Again)
        } else {
            Err(no(&answer))
        }
    };
    upload.run(
        |at, length, body| {
            if at == size {
                return Ok(Step::Done(()));
            }
            append(at, length, body)
        },
        // Nothing, at the place we believe in: it corrects us.
        || append(last.get(), 0, SendBody::none()),
    )?;

    access.replace(client.access(token)?);
    let commit = json!({
        "cursor": { "session_id": session, "offset": size },
        "commit": { "path": format!("/{}", file_name(name)), "mode": "add", "autorename": true },
    });
    let finished = call("finish", &commit, 0, SendBody::none())?;
    let finished_json = finished.json();
    let path = match finished_json["path_lower"].as_str() {
        Some(path) if finished.ok() => path,
        _ => return Err(no(&finished)),
    };
    let shared = client.http.json(
        &format!("{}/sharing/create_shared_link_with_settings", client.at.api),
        &access.borrow(),
        &json!({ "path": path }),
    )?;
    match shared.json()["url"].as_str() {
        Some(link) if shared.ok() => Ok(link.to_owned()),
        _ => Err(no(&shared)),
    }
}

/// JSON for a header: only ASCII may be in it.
fn ascii(value: &Value) -> String {
    let mut out = String::new();
    for unit in value.to_string().encode_utf16() {
        match u8::try_from(unit) {
            Ok(b) if (0x20..0x7f).contains(&b) => out.push(char::from(b)),
            _ => out.push_str(&format!("\\u{unit:04x}")),
        }
    }
    out
}

/// Without what a path cannot have.
fn file_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if "/\\:*?\"<>|".contains(c) || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    name.trim_matches([' ', '.']).to_owned()
}

fn no(answer: &Answer) -> ShareError {
    let said = answer.json()["error_summary"].as_str().unwrap_or_default().to_owned();
    if said.contains("insufficient_space") {
        return ShareError::Full;
    }
    refused(answer)
}

pub(crate) fn sign_out(client: &Client, token: &str) -> Result<(), ShareError> {
    let access = match client.access(token) {
        Err(ShareError::SignedOut) => return Ok(()),
        access => access?,
    };
    // Takes back the token that was kept, too.
    let answer = client.http.send(
        "POST",
        &format!("{}/auth/token/revoke", client.at.api),
        &[("Authorization", &format!("Bearer {access}"))],
        SendBody::none(),
    )?;
    if answer.ok() { Ok(()) } else { Err(refused(&answer)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_and_names_are_clean() {
        assert_eq!(ascii(&json!({ "a": "é\u{1f600}" })), r#"{"a":"\u00e9\ud83d\ude00"}"#);
        assert_eq!(file_name(" a/b: c?.mp4"), "a-b- c-.mp4");
    }
}
