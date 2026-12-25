//! Spike of spec 019, questions A and B: do two devices reach each other, how fast, directly or
//! through a relay. No music, no library, no account.
//!
//! room-probe                       asks what to do (for a friend)
//! room-probe host [flags]          prints a code and answers guests until closed
//! room-probe join <code> [flags]   tries to connect again and again, writes room-probe.jsonl
//! room-probe report <log>          sums a log up
//!
//! Flags: --pair <word> --tries <n> --pause <s> --relay <url> --relay-only --portmap

mod code;
mod report;

use std::io::Write;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use code::Code;
use mixtape_room_link::{Guest, Host, Link, LinkError, Options, PathKind};
use report::{Rtt, Try};

const LOG: &str = "room-probe.jsonl";
const CONNECT_LIMIT: Duration = Duration::from_secs(20);
const PING_EVERY: Duration = Duration::from_millis(500);
/// How long a try watches the path: hole punching needs a few seconds.
const WATCH: Duration = Duration::from_secs(10);
const PING_LIMIT: Duration = Duration::from_secs(5);
/// Members at once: a stranger with the code cannot open more.
const MAX_LINKS: usize = 4;

#[derive(Debug, Clone, PartialEq)]
struct Args {
    pair: String,
    tries: u32,
    pause: u64,
    link: Mode,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Mode {
    relay: Option<String>,
    relay_only: bool,
    portmap: bool,
}

impl From<&Mode> for Options {
    fn from(o: &Mode) -> Self {
        Options {
            relay: o.relay.clone(),
            relay_only: o.relay_only,
            portmap: o.portmap,
            local: None,
        }
    }
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        pair: "test".into(),
        tries: 7,
        pause: 15,
        link: Mode::default(),
    };
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag}: value missing"));
        match flag.as_str() {
            "--pair" => a.pair = value()?,
            "--tries" => a.tries = value()?.parse().map_err(|_| "--tries: not a number")?,
            "--pause" => a.pause = value()?.parse().map_err(|_| "--pause: not a number")?,
            "--relay" => a.link.relay = Some(value()?),
            "--relay-only" => a.link.relay_only = true,
            "--portmap" => a.link.portmap = true,
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    Ok(a)
}

async fn host(a: &Args) -> Result<(), LinkError> {
    let host = Host::open(&(&a.link).into()).await?;
    let mut secret = [0; 16];
    getrandom::fill(&mut secret).map_err(|e| LinkError::Start(e.to_string()))?;
    let code = Code {
        key: host.key(),
        secret,
        relay: host.relay(),
    };
    println!(
        "\nКод для второго устройства (скопируйте целиком):\n\n{}\n",
        code.encode()
    );
    println!("Не закрывайте это окно, пока идёт проверка.");
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_LINKS));
    let mut n = 0;
    while let Some(link) = host.accept().await {
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            link.close();
            continue;
        };
        n += 1;
        tokio::spawn(async move {
            let answered = answer(link, secret).await;
            println!(
                "Подключение {n}: {}",
                if answered { "есть" } else { "отказ" }
            );
            drop(slot);
        });
    }
    Ok(())
}

/// Answers a guest who knows the secret: every frame goes back as it came.
async fn answer(mut link: Link, secret: [u8; 16]) -> bool {
    match tokio::time::timeout(Duration::from_secs(10), link.recv()).await {
        Ok(Ok(hello)) if hello == secret => {}
        _ => {
            link.close();
            return false;
        }
    }
    if link.send(b"ok").await.is_err() {
        return false;
    }
    while let Ok(Ok(frame)) = tokio::time::timeout(Duration::from_secs(30), link.recv()).await {
        if frame.len() > 64 || link.send(&frame).await.is_err() {
            break;
        }
    }
    true
}

async fn one_try(a: &Args, code: &Code) -> Try {
    let mut t = Try {
        pair: a.pair.clone(),
        at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        portmap: a.link.portmap,
        relay_only: a.link.relay_only,
        connect_ms: None,
        direct_ms: None,
        relay_rtt: None,
        direct_rtt: None,
        lost_pings: 0,
        error: None,
    };
    // A new endpoint every time: a person joins a room from nothing.
    let started = Instant::now();
    let guest = match Guest::open(&(&a.link).into()).await {
        Ok(g) => g,
        Err(e) => {
            t.error = Some(e.to_string());
            return t;
        }
    };
    if let Err(e) = watch(&guest, code, started, &mut t).await {
        t.error = Some(e.to_string());
    }
    guest.close().await;
    t
}

async fn watch(guest: &Guest, code: &Code, started: Instant, t: &mut Try) -> Result<(), LinkError> {
    let mut link = guest
        .connect(
            &code.key,
            code.relay.as_deref(),
            &code.secret,
            CONNECT_LIMIT,
        )
        .await?;
    let left = CONNECT_LIMIT.saturating_sub(started.elapsed());
    tokio::time::timeout(left, link.recv())
        .await
        .map_err(|_| LinkError::Unreachable("no answer".into()))??;
    t.connect_ms = Some(started.elapsed().as_millis() as u64);
    let joined = Instant::now();
    let (mut relay, mut direct) = (Vec::new(), Vec::new());
    let mut n = 0u32;
    while joined.elapsed() < WATCH {
        let before = link.path().map(|p| p.kind);
        if before == Some(PathKind::Direct) && t.direct_ms.is_none() {
            t.direct_ms = Some(joined.elapsed().as_millis() as u64);
        }
        n += 1;
        let sent = Instant::now();
        link.send(&n.to_be_bytes()).await?;
        match tokio::time::timeout(PING_LIMIT, link.recv()).await {
            Ok(r) => {
                r?;
            }
            Err(_) => {
                t.lost_pings += 1;
                return Err(LinkError::Closed(
                    "a message was not answered in 5 s".into(),
                ));
            }
        }
        let ms = sent.elapsed().as_secs_f64() * 1000.0;
        // A ping during the change of path belongs to neither.
        match (before, link.path().map(|p| p.kind)) {
            (Some(PathKind::Relay), Some(PathKind::Relay)) => relay.push(ms),
            (Some(PathKind::Direct), Some(PathKind::Direct)) => direct.push(ms),
            _ => {}
        }
        tokio::time::sleep(PING_EVERY).await;
    }
    t.relay_rtt = Rtt::of(relay);
    t.direct_rtt = Rtt::of(direct);
    link.close();
    Ok(())
}

async fn join(a: &Args, code: &Code) -> std::io::Result<()> {
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOG)?;
    let mut all = Vec::new();
    for n in 1..=a.tries {
        let t = one_try(a, code).await;
        let how = match (&t.error, t.connect_ms, t.direct_ms) {
            (Some(e), None, _) => format!("не получилось ({e})"),
            (Some(e), Some(ms), _) => format!("соединились за {ms} мс, потом обрыв ({e})"),
            (None, Some(ms), Some(_)) => format!("соединились за {ms} мс, напрямую"),
            (None, ms, None) => format!("соединились за {} мс, через посредника", ms.unwrap_or(0)),
            (None, None, Some(_)) => "?".into(),
        };
        println!("Попытка {n} из {}: {how}", a.tries);
        writeln!(log, "{}", serde_json::to_string(&t)?)?;
        all.push(t);
        if n < a.tries {
            tokio::time::sleep(Duration::from_secs(a.pause)).await;
        }
    }
    println!("\n{}", report::summary(&all));
    println!("Готово. Пришлите файл {LOG}, он лежит рядом с программой.");
    Ok(())
}

fn ask(text: &str) -> Option<String> {
    print!("{text}");
    std::io::stdout().flush().ok()?;
    let mut s = String::new();
    (std::io::stdin().read_line(&mut s).ok()? > 0).then(|| s.trim().to_string())
}

const NOTICE: &str = "Проверка соединения для комнат Mixtape.\n\
    Программа соединяет два устройства и меряет, быстро ли и напрямую ли они нашли друг друга.\n\
    Второе устройство увидит ваш IP-адрес, а вы его. Служба n0 (iroh) поможет им встретиться.\n\
    Музыка, файлы и имена не передаются. В журнал адреса не пишутся.\n";

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let mut it = std::env::args().skip(1);
    let result = match it.next().as_deref() {
        None => dialog().await,
        Some("host") => match parse(it) {
            Ok(a) => host(&a).await.map_err(|e| e.to_string()),
            Err(e) => Err(e),
        },
        Some("join") => match it.next().as_deref().and_then(Code::decode) {
            Some(code) => match parse(it) {
                Ok(a) => join(&a, &code).await.map_err(|e| e.to_string()),
                Err(e) => Err(e),
            },
            None => Err("the code is missing or damaged".into()),
        },
        Some("report") => match it.next().map(std::fs::read_to_string) {
            Some(Ok(log)) => {
                let (tries, bad) = report::read(&log);
                print!("{}", report::summary(&tries));
                if bad > 0 {
                    println!("unreadable lines: {bad}");
                }
                Ok(())
            }
            _ => Err("cannot read the log".into()),
        },
        Some(other) => Err(format!("unknown command {other}")),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Ошибка: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn dialog() -> Result<(), String> {
    println!("{NOTICE}");
    let gone = || "ввод закрыт".to_string();
    let r = match ask("1 — получить код, 2 — ввести код, Enter — выйти: ")
        .ok_or_else(gone)?
        .as_str()
    {
        "1" => {
            let a = parse(std::iter::empty())?;
            host(&a).await.map_err(|e| e.to_string())
        }
        "2" => {
            let code = ask("Вставьте код: ").ok_or_else(gone)?;
            match Code::decode(&code) {
                Some(code) => {
                    let mut a = parse(std::iter::empty())?;
                    a.pair = "friend".into();
                    join(&a, &code).await.map_err(|e| e.to_string())
                }
                None => Err("код не подошёл, скопируйте его целиком".into()),
            }
        }
        _ => return Ok(()),
    };
    if let Err(e) = &r {
        println!("Ошибка: {e}");
    }
    ask("Нажмите Enter, чтобы закрыть. ");
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Args, String> {
        parse(s.split_whitespace().map(String::from))
    }

    #[test]
    fn flags() {
        let a = args("--pair home-phone --tries 20 --pause 0 --portmap --relay-only --relay https://r.example").unwrap();
        assert_eq!((a.pair.as_str(), a.tries, a.pause), ("home-phone", 20, 0));
        assert!(a.link.portmap && a.link.relay_only);
        assert_eq!(a.link.relay.as_deref(), Some("https://r.example"));
        assert_eq!(args("").unwrap().link, Mode::default());
        for bad in ["--tries", "--tries x", "--what"] {
            assert!(args(bad).is_err(), "{bad}");
        }
    }
}
