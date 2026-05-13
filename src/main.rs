mod watcher;

use clap::Parser;
use dotenvy::from_path;
use std::{env, path::Path};

// cli flags
#[derive(Parser, Debug)]
struct Args {
    #[arg(long, short = 'd')]
    dir: Option<String>,

    #[arg(long, short = 'r')]
    run: Option<String>,

    #[arg(long, short = 'i')]
    ignore_file: Option<String>,
}

// config file
#[derive(Debug)]
struct Settings {
    dir: Option<String>,
    run: String,
    ignore_file: Option<String>,
}

impl Settings {
    fn load(args: Args) -> Result<Self, Box<dyn std::error::Error>> {
        let config_path = Path::new(".watcher.config");

        if config_path.exists() {
            from_path(config_path)?;

            let run = env::var("RUN").map_err(|_| "RUN is required in .watcher.config")?;

            Ok(Self {
                dir: env::var("DIR").ok(),
                run,
                ignore_file: env::var("IGNORE_FILE").ok(),
            })
        } else {
            Ok(Self {
                dir: args.dir,
                run: args.run.ok_or(
                    "RUN is required on the CLI
when .watcher.config is missing",
                )?,
                ignore_file: args.ignore_file,
            })
        }
    }

    fn normalize_dir(dir: Option<String>) -> Option<String> {
        match dir.as_deref() {
            None => Some(
                std::env::current_dir()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            ),
            Some(".") => Some(
                std::env::current_dir()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            ),
            Some(_) => dir,
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let mut settings = Settings::load(args)?;

    settings.dir = Settings::normalize_dir(settings.dir);

    watcher::start_watcher(
        &settings.dir.as_deref().unwrap(),
        &settings.run,
        settings.ignore_file.as_deref(),
    )?;

    Ok(())
}

// fn main() {
//     let mut args = Args::parse();
//     let settings = Settings::load(args).unwrap();

//     if args.dir.is_none() {
//         args.dir = Some(
//             std::env::current_dir()
//                 .unwrap()
//                 .to_string_lossy()
//                 .into_owned(),
//         );
//     } else {
//         if args.dir.as_deref().unwrap() == "." {
//             args.dir = Some(
//                 std::env::current_dir()
//                     .unwrap()
//                     .to_string_lossy()
//                     .into_owned(),
//             );
//         }
//     }

//     watcher::start_watcher(
//         &args.dir.as_deref().unwrap(),
//         &args.run,
//         args.ignore_file.as_deref(),
//     )
//     .unwrap();
// }
