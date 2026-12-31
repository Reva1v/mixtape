//! Mixtape's session in a process of its own, without a browser window, driven by Droplet
//! Island over a named pipe (the island's specs/054, `contracts/engine-protocol.md`).

pub mod api;
pub mod calls;
pub mod core;
pub mod host;
pub mod likes;
pub mod link;
pub mod link_in;
mod log;
pub mod owner;
pub mod phone;
pub mod proto;
pub mod serve;
pub mod sidecar;
pub mod status;
#[rustfmt::skip]
pub mod table;
pub mod types;
mod window;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use tauri::RunEvent;

/// `--pipe <name> --parent <pid> [--after-rollback]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub pipe: String,
    pub parent: u32,
    pub after_rollback: bool,
}

/// Every pipe of an engine starts with this, then 32 hex digits, new for every launch.
pub const PIPE_PREFIX: &str = r"\\.\pipe\droplet-mixtape-";

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut args = args.into_iter();
    let (mut pipe, mut parent, mut after_rollback) = (None, None, false);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--pipe" if pipe.is_none() => pipe = Some(value()?),
            "--parent" if parent.is_none() => {
                let v = value()?;
                let pid = v.parse::<u32>().ok().filter(|p| *p != 0);
                parent = Some(pid.ok_or_else(|| format!("not a process id: {v}"))?);
            }
            "--after-rollback" => after_rollback = true,
            _ => return Err(format!("unexpected argument: {arg}")),
        }
    }
    let pipe = pipe.ok_or("--pipe is missing")?;
    let id = pipe.strip_prefix(PIPE_PREFIX);
    if !id.is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(format!("not an engine's pipe: {pipe}"));
    }
    Ok(Args {
        pipe,
        parent: parent.ok_or("--parent is missing")?,
        after_rollback,
    })
}

/// The version before this start failed and may have migrated the library past what this one opens.
/// A failure is only logged: the session then says why the library does not open.
fn restore_library() {
    use mixtape_library::{DataPaths, rollback};
    let restored = DataPaths::default_root().map(|root| rollback::restore(&root.join("mixtape.db")));
    match restored {
        Ok(Ok(outcome)) => tracing::info!(?outcome, "engine: after a rollback"),
        Ok(Err(e)) => tracing::warn!(error = %e, "engine: the library's copy was not put back"),
        Err(e) => tracing::warn!(error = %e, "engine: no data folder"),
    }
}

/// Makes the pipe, opens the session and serves the island until it leaves; never returns.
pub fn run(context: tauri::Context, args: Args) {
    // The pipe first: the island may connect while the session opens, and a taken name
    // ends the engine before it touches anything.
    let server = tauri::async_runtime::block_on(async {
        mixtape_session::handoff::pipe::create_single(&args.pipe)
    });
    let server = match server {
        Ok(server) => server,
        Err(e) => {
            eprintln!("pipe: {e}");
            std::process::exit(serve::EXIT_PIPE);
        }
    };
    log::start();
    if args.after_rollback {
        restore_library();
    }
    if let Err(e) = window::identify() {
        tracing::warn!(error = %e, "engine: no application id");
    }
    sidecar::keep_tools_with_engine();
    let shared = Arc::new(host::Shared::default());
    let setup = shared.clone();
    let built = tauri::Builder::default()
        .plugin(mixtape_session::plugin(Arc::new(host::EngineHost(shared))))
        .setup(move |app| {
            match window::create() {
                Ok(hwnd) => setup.hwnd.store(hwnd, Ordering::Relaxed),
                Err(e) => tracing::warn!(error = %e, "engine: no window for SMTC"),
            }
            // The session opens when the owner machine asks for it.
            let env = crate::core::Env::real();
            let core = crate::core::Core::new(app.handle().clone(), env, setup.clone());
            let options = serve::Options::new(args.parent);
            tauri::async_runtime::spawn(async move {
                let code = serve::serve(server, options, core).await;
                std::process::exit(code);
            });
            Ok(())
        })
        .build(context);
    match built {
        // No window, ever: only the pipe ends the engine.
        Ok(app) => app.run(|_app, event| {
            if let RunEvent::ExitRequested {
                code: None, api, ..
            } = event
            {
                api.prevent_exit();
            }
        }),
        Err(e) => {
            eprintln!("engine: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(|a| (*a).to_owned()))
    }

    const PIPE: &str = r"\\.\pipe\droplet-mixtape-0123456789abcdef0123456789ABCDEF";

    #[test]
    fn the_island_s_arguments_are_read_in_any_order() {
        let args = parse(&["--parent", "42", "--pipe", PIPE]).unwrap();
        assert_eq!(
            args,
            Args {
                pipe: PIPE.into(),
                parent: 42,
                after_rollback: false
            }
        );
        assert!(
            parse(&["--pipe", PIPE, "--parent", "42", "--after-rollback"])
                .unwrap()
                .after_rollback
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let short = &PIPE[..PIPE.len() - 1];
        let app = r"\\.\pipe\mixtape-S-1-5-21-island";
        for bad in [
            &[][..],
            &["--pipe", PIPE],
            &["--parent", "42"],
            &["--pipe", PIPE, "--parent", "0"],
            &["--pipe", PIPE, "--parent", "-1"],
            &["--pipe", PIPE, "--parent"],
            &["--pipe", short, "--parent", "42"],
            &["--pipe", app, "--parent", "42"],
            &["--pipe", PIPE, "--parent", "42", "--pipe", PIPE],
            &["--pipe", PIPE, "--parent", "42", "--probe"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
