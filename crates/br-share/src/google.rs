//! Google Drive (API v3, resumable uploads).

use std::path::Path;

use serde_json::json;
use ureq::SendBody;

use crate::http::{Answer, Step, Upload, refused};
use crate::{Addresses, Client, Control, ShareError};

/// Only the files this app makes. `consent`: Google gives a lasting token
/// only when it asks.
pub(crate) const ASK: &[(&str, &str)] = &[
    ("scope", "https://www.googleapis.com/auth/drive.file"),
    ("access_type", "offline"),
    ("prompt", "consent"),
];

pub(crate) fn addresses() -> Addresses {
    Addresses {
        sign_in: "https://accounts.google.com/o/oauth2/v2/auth".into(),
        token: "https://oauth2.googleapis.com/token".into(),
        api: "https://www.googleapis.com/drive/v3".into(),
        upload: "https://www.googleapis.com/upload/drive/v3".into(),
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
    let size = upload.size.to_string();
    let access = client.access(token)?;
    let about = json!({ "name": name, "mimeType": "video/mp4" }).to_string();
    let begun = client.http.send(
        "POST",
        &format!("{}/files?uploadType=resumable&fields=id,webViewLink", client.at.upload),
        &[
            ("Authorization", &format!("Bearer {access}")),
            ("Content-Type", "application/json; charset=UTF-8"),
            ("X-Upload-Content-Type", "video/mp4"),
            ("X-Upload-Content-Length", &size),
        ],
        SendBody::from_reader(&mut about.as_bytes()),
    )?;
    // This address is only for this file, and lasts a week.
    let to = match &begun.location {
        Some(location) if begun.ok() => location.clone(),
        _ => return Err(no(&begun)),
    };
    let put = |range: &str, length: &str, body: SendBody<'_>| {
        let headers = [("Content-Range", range), ("Content-Length", length)];
        let answer = client.http.send("PUT", &to, &headers, body)?;
        match answer.status {
            308 => Ok(Step::At(received(answer.range.as_deref()))),
            _ if answer.ok() => Ok(Step::Done(answer.json())),
            _ if answer.is_passing() => Ok(Step::Again),
            _ => Err(no(&answer)),
        }
    };
    let sent = upload.run(
        |at, length, body| {
            let range = format!("bytes {at}-{}/{size}", (at + length).saturating_sub(1));
            put(&range, &length.to_string(), body)
        },
        || put(&format!("bytes */{size}"), "0", SendBody::none()),
    )?;
    let (Some(id), Some(link)) = (sent["id"].as_str(), sent["webViewLink"].as_str()) else {
        return Err(ShareError::Refused("it gave no link".into()));
    };
    // Sending may have taken longer than the first token lasts.
    let access = client.access(token)?;
    let shared = client.http.json(
        &format!("{}/files/{id}/permissions", client.at.api),
        &access,
        &json!({ "role": "reader", "type": "anyone" }),
    )?;
    if !shared.ok() {
        return Err(no(&shared));
    }
    Ok(link.to_owned())
}

/// From "bytes=0-1023"; nothing has arrived without it.
fn received(range: Option<&str>) -> u64 {
    range
        .and_then(|r| r.rsplit_once('-'))
        .and_then(|(_, last)| last.trim().parse::<u64>().ok())
        .map_or(0, |last| last + 1)
}

fn no(answer: &Answer) -> ShareError {
    if answer.json()["error"]["errors"][0]["reason"] == "storageQuotaExceeded" {
        return ShareError::Full;
    }
    refused(answer)
}

pub(crate) fn sign_out(client: &Client, token: &str) -> Result<(), ShareError> {
    let address = client.at.token.replace("/token", "/revoke");
    let answer = client.http.form(&address, &[("token", token)])?;
    // 400: it already was useless.
    if answer.ok() || answer.status == 400 {
        Ok(())
    } else {
        Err(refused(&answer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_say_how_much_arrived() {
        assert_eq!(received(Some("bytes=0-1048575")), 1_048_576);
        assert_eq!((received(None), received(Some("?"))), (0, 0));
    }
}
