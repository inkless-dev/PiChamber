//! `replay-server --port 4900 [--host 127.0.0.1] [--speed 1.0]
//! [--scenario-dir path] [--heartbeat-ms 15000] [--stream-epoch hex]
//! [--extra-controls file.json]`

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use replay_server::{Config, Server};

const USAGE: &str = "usage: replay-server [--port 4900] [--host 127.0.0.1] [--speed 1.0] \
[--scenario-dir DIR] [--heartbeat-ms 15000] [--stream-epoch HEX] [--extra-controls FILE]";

fn parse(args: &[String]) -> Result<Config, String> {
    let mut config = Config::default();
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        if flag == "-h" || flag == "--help" {
            return Err(String::new());
        }
        let value = iter.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let bad = |what: &str| format!("bad {what}: {value}");
        match flag.as_str() {
            "--port" => config.port = value.parse().map_err(|_| bad("port"))?,
            "--host" => config.host = value.clone(),
            "--speed" => config.speed = value.parse().map_err(|_| bad("speed"))?,
            "--scenario-dir" => config.scenario_dir = PathBuf::from(value),
            "--heartbeat-ms" => {
                config.heartbeat =
                    Duration::from_millis(value.parse().map_err(|_| bad("heartbeat"))?)
            }
            "--stream-epoch" => config.stream_epoch = Some(value.clone()),
            "--extra-controls" => {
                let text = std::fs::read_to_string(value).map_err(|e| format!("{value}: {e}"))?;
                config.extra_controls =
                    serde_json::from_str(&text).map_err(|e| format!("{value}: {e}"))?
            }
            other => return Err(format!("unknown flag {other}")),
        }
    }
    Ok(config)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config = match parse(&args) {
        Ok(config) => config,
        Err(message) => {
            if !message.is_empty() {
                eprintln!("{message}");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let speed = config.speed;
    let server = match Server::start(config) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("replay-server: {error}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "replay-server listening on http://{} (speed {speed}, epoch {})",
        server.addr(),
        server.stream_epoch()
    );
    for (name, id) in server.scenarios() {
        println!("  fixture {name}: session {id}");
    }
    server.wait();
    ExitCode::SUCCESS
}
