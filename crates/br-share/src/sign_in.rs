//! Signing in with the browser (OAuth 2.0 for native apps, RFC 8252, with
//! PKCE): the service sends the browser back to an address on this computer,
//! where the app waits for it.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use url::Url;

use crate::http::refused;
use crate::{Client, Control, Service, ShareError};

const PATIENCE: Duration = Duration::from_secs(5 * 60);
const NOTICE: Duration = Duration::from_millis(100);
const READING: Duration = Duration::from_secs(3);
const LONGEST: usize = 16 * 1024;
/// Dropbox only comes back to addresses it was told in advance:
/// `http://127.0.0.1:<port>/` with each of these.
const PORTS: [u16; 3] = [47_813, 47_814, 47_815];

pub(crate) fn sign_in(
    client: &Client,
    open: impl FnOnce(&str) -> std::io::Result<()>,
    done: &str,
    control: &Control,
) -> Result<Option<String>, ShareError> {
    let ports: &[u16] = match client.service {
        Service::GoogleDrive => &[0],
        Service::Dropbox => &PORTS,
    };
    let system = |e: std::io::Error| ShareError::System(e.to_string());
    let addresses: Vec<_> = ports.iter().map(|p| (Ipv4Addr::LOCALHOST, *p).into()).collect();
    let listener = TcpListener::bind(&addresses[..]).map_err(system)?;
    listener.set_nonblocking(true).map_err(system)?;
    let back = format!("http://127.0.0.1:{}/", listener.local_addr().map_err(system)?.port());

    let (verifier, state) = (random()?, random()?);
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
    let mut address = Url::parse(&client.at.sign_in).map_err(|e| ShareError::System(e.to_string()))?;
    address
        .query_pairs_mut()
        .append_pair("client_id", &client.app.id)
        .append_pair("redirect_uri", &back)
        .append_pair("response_type", "code")
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state)
        .extend_pairs(match client.service {
            Service::GoogleDrive => crate::google::ASK,
            Service::Dropbox => crate::dropbox::ASK,
        });
    open(address.as_str()).map_err(|e| ShareError::Browser(e.to_string()))?;

    let Some(code) = wait(&listener, &state, done, control)? else {
        return Ok(None);
    };
    let mut fields = vec![
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &back),
        ("client_id", &client.app.id),
        ("code_verifier", &verifier),
    ];
    if let Some(secret) = &client.app.secret {
        fields.push(("client_secret", secret));
    }
    let answer = client.http.form(&client.at.token, &fields)?;
    match answer.json()["refresh_token"].as_str() {
        Some(token) if answer.ok() => Ok(Some(token.to_owned())),
        _ => Err(refused(&answer)),
    }
}

/// 43 letters nobody can guess.
fn random() -> Result<String, ShareError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| ShareError::System(e.to_string()))?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

/// The code the browser comes back with; `None` when cancelled.
fn wait(listener: &TcpListener, state: &str, done: &str, control: &Control) -> Result<Option<String>, ShareError> {
    let deadline = Instant::now() + PATIENCE;
    while !control.is_cancelled() {
        match listener.accept() {
            Ok((stream, _)) => match answer(stream, state, done) {
                Ok(Some(result)) => return result.map(Some),
                // Not for us: a browser also asks for an icon, and any
                // program on this computer may knock.
                Ok(None) => {}
                Err(e) => tracing::debug!("signing in: {e}"),
            },
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err(ShareError::TooLong);
                }
                std::thread::sleep(NOTICE);
            }
            Err(e) => return Err(ShareError::System(e.to_string())),
        }
    }
    Ok(None)
}

/// Reads one request; `None` if it is not the browser coming back.
fn answer(mut stream: TcpStream, state: &str, done: &str) -> std::io::Result<Option<Result<String, ShareError>>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(READING))?;
    stream.set_write_timeout(Some(READING))?;
    let mut request = Vec::new();
    let mut buffer = [0; 2048];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < LONGEST {
        let n = stream.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..n]);
    }
    let request = String::from_utf8_lossy(&request);
    let result = request
        .strip_prefix("GET ")
        .and_then(|r| r.split_once(' '))
        .and_then(|(path, _)| Url::parse("http://127.0.0.1/").ok()?.join(path).ok())
        .and_then(|url| read_answer(&url, state));
    let (status, text) = match &result {
        Some(Ok(_)) => ("200 OK", done),
        Some(Err(_)) => ("200 OK", ""),
        None => ("404 Not Found", ""),
    };
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>Better Record</title><body style=\"margin:0;height:100vh;display:grid;\
         place-items:center;background:#09090b;color:#fafafa;font:600 20px system-ui\">{text}</body>"
    );
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
        page.len()
    )?;
    Ok(result)
}

fn read_answer(url: &Url, state: &str) -> Option<Result<String, ShareError>> {
    let value = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    if value("state")? != state {
        return None;
    }
    if let Some(code) = value("code") {
        return Some(Ok(code));
    }
    let error = value("error")?;
    Some(Err(if error == "access_denied" {
        ShareError::Denied
    } else {
        ShareError::Refused(error)
    }))
}
