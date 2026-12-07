//! `kitchen-config` - used by the snap's configure hook.
//!
//!   kitchen-config keys        print the option keys the hook should read
//!   kitchen-config normalize   read `snapctl get -d <key>` objects on stdin,
//!                              validate, print normalized config.json
//!
//! Deliberately free of GTK so it runs in the hook environment, which has
//! none of the gnome extension's runtime libraries on its library path.

use std::io::{self, Read, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    match cmd.as_str() {
        "keys" => {
            println!("{}", kitchen_config::KEYS.join(" "));
            ExitCode::SUCCESS
        }
        "normalize" => {
            let mut input = String::new();
            if let Err(e) = io::stdin().read_to_string(&mut input) {
                eprintln!("kitchen-shell: cannot read config: {e}");
                return ExitCode::FAILURE;
            }
            let result = kitchen_config::merge_documents(&input)
                .and_then(|raw| kitchen_config::from_snap_config(&raw));
            match result {
                Ok(cfg) => {
                    let json = serde_json::to_string_pretty(&cfg).expect("config serializes");
                    let mut out = io::stdout().lock();
                    if writeln!(out, "{json}").is_err() {
                        return ExitCode::FAILURE;
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("kitchen-shell: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("usage: kitchen-config keys|normalize");
            ExitCode::from(2)
        }
    }
}
