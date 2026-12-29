// No console window when Windows starts it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use ps_daemon::{app, config::Config, uninstall};
use std::process::ExitCode;

fn main() -> ExitCode {
    let cfg = match Config::parse(std::env::args().skip(1)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build();
    let r = match rt {
        Ok(rt) => {
            let r = match cfg.uninstall {
                Some(everything) => rt.block_on(uninstall::run(&cfg, everything)),
                None => rt.block_on(app::run(cfg)),
            };
            rt.shutdown_timeout(std::time::Duration::from_secs(2));
            r
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
