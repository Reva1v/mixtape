//! `build_opra <database_v1.jsonl> <opra.tsv> [date] [sha256]`, run by
//! `scripts/update-opra.ps1`.

use std::process::ExitCode;

use mixtape_headphones::import;

fn run(args: &[String]) -> Result<import::Report, String> {
    let [input, output, rest @ ..] = args else {
        return Err("usage: build_opra <in.jsonl> <out.tsv> [date] [sha256]".into());
    };
    let date = rest.first().map_or("unknown", String::as_str);
    let sha256 = rest.get(1).map_or("unknown", String::as_str);
    let source = std::fs::read_to_string(input).map_err(|e| format!("{input}: {e}"))?;
    let (text, report) = import::build(&source, date, sha256)?;
    std::fs::write(output, text).map_err(|e| format!("{output}: {e}"))?;
    Ok(report)
}

fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(report) => {
            println!("{report:?}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
