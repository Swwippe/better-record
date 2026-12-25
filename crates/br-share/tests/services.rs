//! Both services, played by a small server on this computer that also cuts
//! the connection in the middle of a file.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use br_share::{Addresses, AppId, Client, Control, Service, ShareError};

const SIZE: usize = 20 * 1024 * 1024;

#[derive(Default)]
struct Kept {
    file: Vec<u8>,
    cuts: u32,
    asked: Vec<String>,
}

struct Request {
    path: String,
    headers: HashMap<String, String>,
}

fn answer(mut stream: &TcpStream, status: &str, headers: &str, body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn serve(stream: &TcpStream, kept: &Mutex<Kept>, me: &str) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap() == 0 {
        return;
    }
    let path = line.split(' ').nth(1).unwrap().to_owned();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        headers.insert(name.to_lowercase(), value.to_owned());
    }
    let request = Request { path, headers };
    let header = |name: &str| request.headers.get(name).cloned().unwrap_or_default();
    let length: usize = header("content-length").parse().unwrap_or(0);
    let is_part = request.path == "/session" || request.path.ends_with("append_v2");
    let mut kept = kept.lock().unwrap();
    if is_part && length > 5_000_000 && kept.cuts == 0 {
        // The first part arrives in part.
        kept.cuts += 1;
        let mut some = vec![0; 5_000_000];
        reader.read_exact(&mut some).unwrap();
        kept.file.extend(some);
        return;
    }
    let mut body = vec![0; length];
    if header("transfer-encoding") == "chunked" {
        body = chunks(&mut reader);
    } else {
        reader.read_exact(&mut body).unwrap();
    }
    let text = String::from_utf8_lossy(&body[..body.len().min(4000)]).into_owned();
    kept.asked
        .push(format!("{} {}", request.path, if is_part { "" } else { &text }));
    match request.path.split('?').next().unwrap() {
        "/token" if text.contains("refresh_token=old") => answer(stream, "400 Bad", "", r#"{"error":"invalid_grant"}"#),
        "/token" if text.contains("grant_type=authorization_code") => {
            assert!(text.contains("code=CODE") && text.contains("code_verifier=") && text.contains("client_id=app"));
            answer(stream, "200 OK", "", r#"{"access_token":"now","refresh_token":"kept"}"#);
        }
        "/token" => answer(stream, "200 OK", "", r#"{"access_token":"now"}"#),
        "/files" => {
            assert_eq!(header("authorization"), "Bearer now");
            answer(stream, "200 OK", &format!("Location: {me}/session\r\n"), "");
        }
        "/session" => {
            let range = header("content-range");
            if !range.starts_with("bytes */") {
                assert!(range.starts_with(&format!("bytes {}-", kept.file.len())), "{range}");
                kept.file.extend(body);
            }
            if kept.file.len() == SIZE {
                answer(stream, "200 OK", "", r#"{"id":"7","webViewLink":"https://drive/7"}"#);
            } else {
                let range = format!("Range: bytes=0-{}\r\n", kept.file.len() - 1);
                answer(stream, "308 Resume Incomplete", &range, "");
            }
        }
        "/files/7/permissions" => answer(stream, "200 OK", "", "{}"),
        "/files/upload_session/start" => answer(stream, "200 OK", "", r#"{"session_id":"s"}"#),
        "/files/upload_session/append_v2" => {
            let offset = format!("\"offset\":{},", kept.file.len());
            let argument = header("dropbox-api-arg");
            if argument.contains(&offset) || argument.contains(&offset.replace(',', "}")) {
                kept.file.extend(body);
                answer(stream, "200 OK", "", "null");
            } else {
                let error = format!(r#"{{"error":{{"correct_offset":{}}}}}"#, kept.file.len());
                answer(stream, "409 Conflict", "", &error);
            }
        }
        "/files/upload_session/finish" => {
            assert!(header("dropbox-api-arg").contains(r"/D\u00e9mo.mp4"));
            answer(stream, "200 OK", "", r#"{"path_lower":"/démo.mp4"}"#);
        }
        "/sharing/create_shared_link_with_settings" => {
            assert!(text.contains("/démo.mp4"));
            answer(stream, "200 OK", "", r#"{"url":"https://dropbox/7"}"#);
        }
        other => panic!("asked for {other}"),
    }
}

fn chunks(reader: &mut impl BufRead) -> Vec<u8> {
    let mut body = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let length = usize::from_str_radix(line.trim(), 16).unwrap();
        let mut chunk = vec![0; length + 2];
        reader.read_exact(&mut chunk).unwrap();
        if length == 0 {
            return body;
        }
        body.extend(&chunk[..length]);
    }
}

fn server() -> (String, Arc<Mutex<Kept>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let me = format!("http://{}", listener.local_addr().unwrap());
    let kept = Arc::new(Mutex::new(Kept::default()));
    std::thread::spawn({
        let (kept, me) = (Arc::clone(&kept), me.clone());
        move || {
            for stream in listener.incoming() {
                serve(&stream.unwrap(), &kept, &me);
            }
        }
    });
    (me, kept)
}

fn client(service: Service, me: &str) -> Client {
    let app = AppId {
        id: "app".into(),
        secret: None,
    };
    let at = Addresses {
        sign_in: format!("{me}/sign-in"),
        token: format!("{me}/token"),
        api: me.into(),
        upload: me.into(),
    };
    Client::at(service, app, at)
}

#[test]
fn a_video_arrives_whole_after_a_broken_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("video.mp4");
    let video: Vec<u8> = (0..SIZE).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &video).unwrap();
    for (service, link) in [
        (Service::GoogleDrive, "https://drive/7"),
        (Service::Dropbox, "https://dropbox/7"),
    ] {
        let (me, kept) = server();
        let control = Control::default();
        let sent = client(service, &me).send("kept", &path, "Démo.mp4", &control).unwrap();
        assert_eq!(sent.as_deref(), Some(link));
        assert_eq!(control.progress(), (SIZE as u64, SIZE as u64));
        let kept = kept.lock().unwrap();
        assert_eq!(kept.cuts, 1);
        assert!(kept.file == video, "{service:?}: the file changed on the way");
    }
}

#[test]
fn a_cancelled_or_refused_video_gives_no_link() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("video.mp4");
    std::fs::write(&path, vec![0; 100]).unwrap();
    let (me, _) = server();
    let client = client(Service::Dropbox, &me);
    let refused = client.send("old", &path, "a.mp4", &Control::default());
    assert!(matches!(refused, Err(ShareError::SignedOut)));
    let control = Control::default();
    control.cancel();
    assert!(client.send("kept", &path, "a.mp4", &control).unwrap().is_none());
}

#[test]
fn signing_in_waits_for_the_right_answer() {
    let (me, _) = server();
    let client = client(Service::GoogleDrive, &me);
    let visit = |address: &str| {
        let mut stream = TcpStream::connect(address.split('/').nth(2).unwrap()).unwrap();
        let path = address.splitn(4, '/').nth(3).unwrap();
        write!(stream, "GET /{path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut page = String::new();
        stream.read_to_string(&mut page).unwrap();
        page
    };
    let browser = |answer: &'static str| {
        move |address: &str| {
            let address = url::Url::parse(address).unwrap();
            let get: HashMap<String, String> = address.query_pairs().into_owned().collect();
            assert_eq!(get["code_challenge"].len(), 43);
            std::thread::spawn(move || {
                let back = &get["redirect_uri"];
                assert!(visit(&format!("{back}favicon.ico")).starts_with("HTTP/1.1 404"));
                assert!(visit(&format!("{back}?state=wrong&code=BAD")).starts_with("HTTP/1.1 404"));
                visit(&format!("{back}?state={}&{answer}", get["state"]));
            });
            Ok(())
        }
    };
    let control = Control::default();
    let token = client.sign_in(browser("code=CODE"), "Done", &control).unwrap();
    assert_eq!(token.as_deref(), Some("kept"));
    let denied = client.sign_in(browser("error=access_denied"), "Done", &control);
    assert!(matches!(denied, Err(ShareError::Denied)));
    control.cancel();
    assert!(client.sign_in(|_| Ok(()), "Done", &control).unwrap().is_none());
}
