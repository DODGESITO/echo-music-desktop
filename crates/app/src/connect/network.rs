//! The network side of Echo Connect: the local HTTP API the phone calls, the mDNS announcement
//! and search, and the calls this PC makes to the phone.

use super::protocol::{PREFERRED_PORT, Peer, SERVICE_TYPE};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const MAX_BODY: u64 = 4 * 1024 * 1024;

/// One request from the network, answered on the UI thread.
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: String,
    pub remote: String,
}

/// The local HTTP/1.1 JSON API (port 45871, like the official desktop app; another port if that
/// one is taken). `handle` runs on the UI thread and returns the status and JSON body.
pub struct Server {
    http: Arc<tiny_http::Server>,
    pub port: u16,
}

impl Server {
    pub fn start(handle: fn(Request) -> (u16, String)) -> std::io::Result<Server> {
        let http = tiny_http::Server::http(("0.0.0.0", PREFERRED_PORT))
            .or_else(|_| tiny_http::Server::http(("0.0.0.0", 0)))
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let port = http.server_addr().to_ip().map_or(0, |a| a.port());
        let http = Arc::new(http);
        for n in 0..4 {
            let http = http.clone();
            thread::Builder::new()
                .name(format!("echo-connect-{n}"))
                .spawn(move || serve(&http, handle))?;
        }
        Ok(Server { http, port })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.http.unblock();
    }
}

fn serve(http: &tiny_http::Server, handle: fn(Request) -> (u16, String)) {
    for mut request in http.incoming_requests() {
        let mut body = String::new();
        let too_big = request
            .body_length()
            .is_some_and(|len| len as u64 > MAX_BODY)
            || request
                .as_reader()
                .take(MAX_BODY + 1)
                .read_to_string(&mut body)
                .map_or(true, |n| n as u64 > MAX_BODY);
        let (status, text) = if too_big {
            (413, r#"{"error":"too large"}"#.to_string())
        } else {
            let req = Request {
                method: request.method().as_str().to_uppercase(),
                path: request
                    .url()
                    .split('?')
                    .next()
                    .unwrap_or("")
                    .trim_end_matches('/')
                    .to_string(),
                body,
                remote: request
                    .remote_addr()
                    .map(|a| a.ip().to_string())
                    .unwrap_or_default(),
            };
            on_ui_thread(req, handle)
        };
        let response = tiny_http::Response::from_string(text)
            .with_status_code(status)
            .with_header(
                tiny_http::Header::from_bytes(
                    &b"Content-Type"[..],
                    &b"application/json; charset=utf-8"[..],
                )
                .expect("valid header"),
            );
        let _ = request.respond(response);
    }
}

fn on_ui_thread(req: Request, handle: fn(Request) -> (u16, String)) -> (u16, String) {
    let (tx, rx) = mpsc::channel();
    let sent = slint::invoke_from_event_loop(move || {
        let _ = tx.send(handle(req));
    });
    if sent.is_err() {
        return (503, r#"{"error":"closing"}"#.into());
    }
    rx.recv_timeout(Duration::from_secs(8))
        .unwrap_or((503, r#"{"error":"busy"}"#.into()))
}

/// The IPv4 address Windows uses to reach the network (not a Hyper-V or WSL adapter). No packet
/// is sent: connecting a UDP socket only picks the outgoing interface.
pub fn local_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.168.0.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// mDNS / DNS-SD (`_echomusic._tcp.local.`): announces this PC and finds Echo Music on phones in
/// the same Wi-Fi. TXT records: id, name, platform, ip, version (same as Android).
pub struct Discovery {
    daemon: mdns_sd::ServiceDaemon,
    pub address: Option<Ipv4Addr>,
}

impl Discovery {
    /// `found` gets the full list of peers each time it changes (on a worker thread).
    pub fn start(
        device_id: &str,
        device_name: &str,
        port: u16,
        found: impl Fn(Vec<Peer>) + Send + 'static,
    ) -> Result<Discovery, String> {
        let daemon = mdns_sd::ServiceDaemon::new().map_err(|e| e.to_string())?;
        let address = local_address();
        let short: String = device_id.chars().take(12).collect();
        let ip = address.map(|a| a.to_string()).unwrap_or_default();
        let properties = [
            ("id", device_id),
            ("name", device_name),
            ("platform", "desktop"),
            ("ip", ip.as_str()),
            ("version", "1"),
        ];
        if let Some(addr) = address {
            let info = mdns_sd::ServiceInfo::new(
                SERVICE_TYPE,
                &format!("EchoMusic-{short}"),
                &format!("echomusic-{short}.local."),
                IpAddr::V4(addr),
                port,
                &properties[..],
            )
            .map_err(|e| e.to_string())?;
            daemon.register(info).map_err(|e| e.to_string())?;
        }
        let events = daemon.browse(SERVICE_TYPE).map_err(|e| e.to_string())?;
        let me = device_id.to_string();
        thread::Builder::new()
            .name("echo-connect-mdns".into())
            .spawn(move || {
                let mut peers: HashMap<String, Peer> = HashMap::new();
                while let Ok(event) = events.recv() {
                    match event {
                        mdns_sd::ServiceEvent::ServiceResolved(info) => {
                            if let Some(peer) = to_peer(&info).filter(|p| p.id != me) {
                                peers.insert(info.get_fullname().to_string(), peer);
                            }
                        }
                        mdns_sd::ServiceEvent::ServiceRemoved(_, name) => {
                            peers.remove(&name);
                        }
                        mdns_sd::ServiceEvent::SearchStopped(_) => break,
                        _ => continue,
                    }
                    let mut list: Vec<Peer> = Vec::new();
                    for peer in peers.values() {
                        if !list.iter().any(|p| p.id == peer.id) {
                            list.push(peer.clone());
                        }
                    }
                    list.sort_by_key(|p| p.name.to_lowercase());
                    found(list);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Discovery { daemon, address })
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

fn to_peer(info: &mdns_sd::ServiceInfo) -> Option<Peer> {
    let port = info.get_port();
    if port == 0 {
        return None;
    }
    let prop = |key: &str| {
        info.get_property_val_str(key)
            .map(str::to_string)
            .filter(|v| !v.trim().is_empty())
    };
    let name = info.get_fullname().to_string();
    let host = info
        .get_addresses_v4()
        .into_iter()
        .next()
        .map(|a| a.to_string())
        .or_else(|| prop("ip"))?;
    Some(Peer {
        id: prop("id").unwrap_or_else(|| name.clone()),
        name: prop("name").unwrap_or(name),
        platform: prop("platform").unwrap_or_else(|| "desktop".into()),
        host,
        port,
    })
}

/// Calls to the phone's Echo Connect API (blocking: call from a worker thread).
pub fn get<T: DeserializeOwned>(agent: &ureq::Agent, peer: &Peer, path: &str) -> Result<T, String> {
    let mut response = agent
        .get(&format!("{}{path}", peer.base_url()))
        .config()
        .timeout_global(Some(Duration::from_secs(4)))
        .build()
        .call()
        .map_err(|e| e.to_string())?;
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    serde_json::from_str(if text.trim().is_empty() { "{}" } else { &text })
        .map_err(|e| e.to_string())
}

pub fn post<I: Serialize, T: DeserializeOwned>(
    agent: &ureq::Agent,
    peer: &Peer,
    path: &str,
    body: &I,
    timeout_sec: u64,
) -> Result<T, String> {
    let body = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let mut response = agent
        .post(&format!("{}{path}", peer.base_url()))
        .config()
        .timeout_global(Some(Duration::from_secs(timeout_sec)))
        .build()
        .content_type("application/json; charset=utf-8")
        .send(body)
        .map_err(|e| e.to_string())?;
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    serde_json::from_str(if text.trim().is_empty() { "{}" } else { &text })
        .map_err(|e| e.to_string())
}
