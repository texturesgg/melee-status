//! Minimal MEP-2 CLI: discover hosts (`list`), stream live status (`watch`),
//! or run a loopback HTTP SSE bridge for OBS Browser Sources (`obs`).

use std::env;
use std::process::ExitCode;

use melee_status::{DEFAULT_OBS_SSE_PORT, StatusClient, discover_instances, registry_dir, run_obs_sse_bridge};

fn usage() {
    eprintln!(
        "melee-status — MEP-2 Melee Game Status CLI\n\n\
         USAGE:\n  \
           melee-status list               List running MEP-2 hosts in {}\n  \
           melee-status watch [--raw]      Stream live status from the first running host\n  \
           melee-status obs [--port PORT]  Serve loopback HTTP SSE at http://127.0.0.1:PORT/events (default {DEFAULT_OBS_SSE_PORT})",
        registry_dir().display()
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("list") => match discover_instances() {
            Ok(instances) if instances.is_empty() => {
                println!("No running MEP-2 hosts found in {}", registry_dir().display());
                ExitCode::SUCCESS
            }
            Ok(instances) => {
                for d in instances {
                    let ep = d
                        .transport
                        .unix
                        .as_deref()
                        .or(d.transport.tcp.as_deref())
                        .or(d.transport.pipe.as_deref())
                        .unwrap_or("-");
                    println!("pid={}  {} {}  {}", d.pid, d.host.name, d.host.version, ep);
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        Some("watch") => {
            let raw = args.iter().any(|a| a == "--raw");
            let instances = match discover_instances() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let Some(mut client) = instances.iter().find_map(|d| StatusClient::connect(d).ok()) else {
                eprintln!("No reachable MEP-2 host found in {}", registry_dir().display());
                return ExitCode::FAILURE;
            };
            loop {
                if raw {
                    match client.next_raw_line() {
                        Ok(Some(line)) => println!("{line}"),
                        Ok(None) => break,
                        Err(e) => {
                            eprintln!("error: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                } else {
                    match client.next_message() {
                        Ok(Some(msg)) => println!("{msg:?}"),
                        Ok(None) => break,
                        Err(e) => {
                            eprintln!("error: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                }
            }
            ExitCode::SUCCESS
        }
        Some("obs") => {
            let mut port = DEFAULT_OBS_SSE_PORT;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--port"
                    && let Some(p) = args.get(i + 1)
                {
                    match p.parse::<u16>() {
                        Ok(v) if v != 0 => port = v,
                        _ => {
                            eprintln!("invalid --port value `{p}`");
                            return ExitCode::FAILURE;
                        }
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            }
            eprintln!(
                "MEP-2 OBS overlay: http://127.0.0.1:{port}/\n\
                 MEP-2 SSE stream:  http://127.0.0.1:{port}/events"
            );
            if let Err(e) = run_obs_sse_bridge(port, None) {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        _ => {
            usage();
            ExitCode::FAILURE
        }
    }
}
