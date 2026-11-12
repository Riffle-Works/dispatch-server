//! `dispatch-server`: serve a team's home, or (on a person's machine) carry
//! a core's link to one.

use std::path::Path;

use dispatch_server::cli::Flags;
use dispatch_server::{Config, Deps};

const USAGE: &str = "usage: dispatch-server <command> [--flag value]...

  serve    Serve the website and the link. Settings come from the environment;
           see docs/self-host.md.
  login    --server <url> --token-file <path> [--client <name>]
           Sign a core in: approve the printed code on the website, and the
           device token is kept in <path> (mode 0600).
  bridge   --server <url> --token-file <path>
           Carry a core's pipe to the server's link. Give it to
           `dispatch-core machine add <name> --command ...`.";

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match args.first().map(String::as_str) {
        Some("serve") => serve(),
        Some("login") => login(&args[1..]),
        Some("bridge") => bridge(&args[1..]),
        Some("--version" | "version") => {
            println!("dispatch-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    };
    match outcome {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

fn serve() -> Result<(), String> {
    let config = Config::from_env()?;
    runtime()?.block_on(async move {
        let mut running = dispatch_server::start(config, Deps::from_env()).await?;
        eprintln!("dispatch-server listening on {}", running.addr);
        tokio::select! {
            r = &mut running.task => r.map_err(|e| e.to_string())?.map_err(|e| e.to_string()),
            _ = tokio::signal::ctrl_c() => Ok(()),
        }
    })
}

fn login(args: &[String]) -> Result<(), String> {
    let flags = Flags::parse(args)?;
    let server = flags.need("server")?.to_owned();
    let file = flags.need("token-file")?.to_owned();
    let client = flags.get("client").unwrap_or("a core").to_owned();
    runtime()?
        .block_on(dispatch_server::login::run(
            &server,
            Path::new(&file),
            &client,
        ))
        .map(|_| ())
}

fn bridge(args: &[String]) -> Result<(), String> {
    let flags = Flags::parse(args)?;
    let server = flags.need("server")?.to_owned();
    let token = dispatch_server::bridge::read_token(Path::new(flags.need("token-file")?))?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(dispatch_server::bridge::run(&server, &token))
}
