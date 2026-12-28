//! The proxy that a PAC script names is used. In a file of its own, because
//! the address of the script is set for the whole process.

mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use support::Server;
use wpi_lumiadb::http::{HttpClient, Limits, UreqClient};

#[test]
fn pac_script_names_the_proxy() {
    if ureq::Proxy::try_from_env().is_some() {
        eprintln!("skipped: the environment variables name a proxy, which comes first");
        return;
    }
    // Linux without JavaScriptCoreGTK, see Cargo.toml.
    if !proxyres::execute::is_available() {
        eprintln!("skipped: this system has nothing that runs a PAC script");
        return;
    }

    // A proxy that answers every request itself, also through a tunnel.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            loop {
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if stream.read_line(&mut head).unwrap_or(0) == 0 {
                        break;
                    }
                }
                if head.is_empty() {
                    break;
                }
                let answer = if head.starts_with("CONNECT ") {
                    "HTTP/1.1 200 OK\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nby proxy\n"
                };
                stream.get_mut().write_all(answer.as_bytes()).unwrap();
            }
        }
    });

    let server = Server::start();
    let script = format!(
        "function FindProxyForURL(url, host) {{
            return host == 'firmware.invalid' ? 'PROXY 127.0.0.1:{port}' : 'DIRECT';
        }}"
    );
    server.add_bytes("proxy.pac", script.into_bytes());
    proxyres::config::set_auto_config_url_override(Some(&server.url("proxy.pac")));

    let client = UreqClient::new();
    let limits = Limits::whole(Duration::from_secs(20));
    // The name does not exist, so only the proxy can answer.
    let mut answer = client
        .get("http://firmware.invalid/file", None, limits)
        .unwrap();
    let mut body = String::new();
    answer.body.read_to_string(&mut body).unwrap();
    assert_eq!(body, "by proxy\n");
    // The script says to connect to this one directly, which fails.
    assert!(client.head("http://other.invalid/", limits).is_err());
}
