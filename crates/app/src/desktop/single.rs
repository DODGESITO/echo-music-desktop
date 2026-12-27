//! Only one Echo Music at a time. A second copy (opened again while the first sits in the tray,
//! or started with Windows twice) asks the first one to show its window and quits. Same
//! loopback protocol and port as the Kotlin `SingleInstance`, so the two versions see each other.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

/// Port of the installed app (shared with the Kotlin version). Copies built from source and
/// test profiles use others, so they run next to the installed app.
fn port() -> u16 {
    // A test profile (ECHO_MUSIC_HOME) runs next to the user's own copy.
    if std::env::var_os("ECHO_MUSIC_HOME").is_some() {
        return 47_394;
    }
    if super::is_installed() {
        47_391
    } else {
        47_393
    }
}

/// True when this is the only copy. Otherwise the running one was told to show itself (when
/// `show`) and this one should quit. `on_show` runs on a worker thread.
pub fn acquire(show: bool, on_show: impl Fn() + Send + 'static) -> bool {
    // Snapshot runs (a test hook) quit by themselves and may go side by side.
    if std::env::var_os("ECHO_MUSIC_SNAPSHOT").is_some() {
        return true;
    }
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port()));
    let listener = match TcpListener::bind(address) {
        Ok(listener) => listener,
        // Taken: by another Echo Music (then quit) or by some other program (then run anyway).
        Err(_) => return !notify_running(address, show),
    };
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let _ = client.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            let mut reader = BufReader::new(&client);
            let _ = reader.read_line(&mut line);
            let _ = (&client).write_all(b"echo-music\n");
            if line.trim() == "show" {
                on_show();
            }
        }
    });
    true
}

/// Tells the running copy to come forward; false if what holds the port is not Echo Music.
fn notify_running(address: SocketAddr, show: bool) -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_secs(1)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if stream
        .write_all(if show { b"show\n" } else { b"ping\n" })
        .is_err()
    {
        return false;
    }
    let mut line = String::new();
    let _ = BufReader::new(&stream).read_line(&mut line);
    line.trim() == "echo-music"
}
