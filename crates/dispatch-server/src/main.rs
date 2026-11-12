//! `dispatch-server`: serve a team's home, or (on a person's machine) carry
//! a core's link to one.

use dispatch_server::Config;

const USAGE: &str = "usage: dispatch-server serve

  serve    Serve the website and the link. Settings come from the environment;
           see the README.";

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match args.first().map(String::as_str) {
        Some("serve") => serve(),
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
        let running = dispatch_server::start(config)
            .await
            .map_err(|e| format!("listen: {e}"))?;
        eprintln!("dispatch-server listening on {}", running.addr);
        tokio::select! {
            r = running.task => r.map_err(|e| e.to_string())?.map_err(|e| e.to_string()),
            _ = tokio::signal::ctrl_c() => Ok(()),
        }
    })
}
