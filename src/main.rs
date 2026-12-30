use std::env;
use std::process::ExitCode;

use freebuff::args::{Command, HELP, parse_args};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let args = match parse_args(env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("Run 'freebuff --help' for usage.");
            return ExitCode::from(2);
        }
    };

    if args.help {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if args.version {
        println!("{VERSION}");
        return ExitCode::SUCCESS;
    }

    // The interactive agent, login, doctor, and import flows are not ported yet.
    match args.command {
        Some(Command::Login) => eprintln!("login: not implemented yet"),
        Some(Command::Doctor) => eprintln!("doctor: not implemented yet"),
        Some(Command::Import) => eprintln!("/import: not implemented yet"),
        None => eprintln!("interactive agent: not implemented yet"),
    }
    ExitCode::from(1)
}
