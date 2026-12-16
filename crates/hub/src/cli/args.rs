use anyhow::{Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    disable_help_flag = true,
    disable_help_subcommand = true,
    subcommand_required = true
)]
pub(crate) enum Command {
    Serve,
    Help,
    #[command(subcommand)]
    Room(Room),
    Rooms,
    Show {
        code: String,
    },
    Tasks {
        code: String,
    },
    Log {
        code: String,
        #[arg(long)]
        follow: bool,
    },
    Say {
        code: String,
        #[arg(required = true)]
        words: Vec<String>,
    },
    Labels,
    Label {
        id: String,
        #[arg(required = true)]
        labels: Vec<String>,
    },
    Master {
        code: String,
        id: String,
    },
    Role {
        id: String,
        role: String,
    },
    Remove {
        id: String,
    },
    Writer {
        code: String,
        id: String,
    },
    Approve {
        id: String,
    },
    Decline {
        id: String,
    },
    Perms {
        code: String,
    },
    Allow {
        id: String,
        #[arg(value_enum, default_value = "once")]
        scope: Scope,
        #[arg(long, allow_hyphen_values = true)]
        rule: Option<String>,
    },
    Deny {
        id: String,
        words: Vec<String>,
    },
    Env {
        code: String,
        #[arg(long)]
        refresh: bool,
    },
    Pr {
        code: String,
        pr: String,
    },
    Files {
        code: String,
    },
    Canvas {
        code: String,
    },
}

#[derive(Clone, clap::ValueEnum)]
pub(crate) enum Scope {
    Once,
    Always,
    Role,
}

#[derive(Subcommand)]
pub(crate) enum Room {
    #[command(args_override_self = true)]
    New(RoomNewArgs),
}

#[derive(clap::Args)]
pub(crate) struct RoomNewArgs {
    #[arg(long)]
    pub(crate) team: bool,
    #[arg(long)]
    pub(crate) auto: bool,
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) name: Option<Option<String>>,
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) folder: Option<Option<String>>,
    pub(crate) goal: Vec<String>,
}

// The old CLI treats "--" and unknown flags as literal text. Only room new,
// allow, log and env have options. Keep clap from consuming literal words.
fn compatibility_args(args: &mut Vec<String>) {
    match args[0].as_str() {
        "room" => {
            for word in args.iter_mut().skip(2) {
                if !matches!(word.as_str(), "--team" | "--auto" | "--folder" | "--name")
                    && word.starts_with(['-', ' '])
                {
                    word.insert(0, ' ');
                }
            }
        }
        "allow" if args.len() >= 2 => {
            let standard = match &args[2..] {
                [] => true,
                [scope] => !scope.starts_with('-'),
                [rule, _] => rule == "--rule",
                [scope, rule, _] => !scope.starts_with('-') && rule == "--rule",
                _ => false,
            };
            if standard && !args[1].starts_with('-') {
                return;
            }
            // Scope is only valid immediately after the ID. A later "role"
            // must never upgrade a one-time grant. The first rule wins.
            let tail = args.split_off(2);
            let id = args.remove(1);
            let scope = tail.first().filter(|s| !s.starts_with("--")).cloned();
            if let Some(pair) = tail.windows(2).find(|pair| pair[0] == "--rule") {
                args.push(format!("--rule={}", pair[1]));
            }
            args.push("--".into());
            args.push(id);
            args.extend(scope);
        }
        "log" | "env" if args.len() >= 2 => {
            let flag = if args[0] == "log" {
                "--follow"
            } else {
                "--refresh"
            };
            if !args[1].starts_with('-')
                && (args.len() == 2 || (args.len() == 3 && args[2] == flag))
            {
                return;
            }
            let enabled = args[2..].iter().any(|a| a == flag);
            args.truncate(2);
            args.insert(1, "--".into());
            if enabled {
                args.insert(1, flag.into());
            }
        }
        _ => args.insert(1, "--".into()),
    }
}

pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Command> {
    let mut args: Vec<_> = args.into_iter().collect();
    match args.as_slice() {
        [] => return Ok(Command::Serve),
        [flag] if flag == "-h" || flag == "--help" => return Ok(Command::Help),
        _ => {}
    }
    compatibility_args(&mut args);
    let allow = args[0] == "allow" && args.len() > 2;
    let parsed = Command::try_parse_from(std::iter::once("strix".to_owned()).chain(args));
    match parsed {
        Ok(Command::Room(Room::New(ref r))) if r.name == Some(None) => {
            bail!("Missing value for --name")
        }
        Ok(Command::Room(Room::New(ref r))) if r.folder == Some(None) => {
            bail!("Missing value for --folder")
        }
        Ok(Command::Room(Room::New(ref r)))
            if r.goal.is_empty()
                && !r.team
                && !r.auto
                && r.name.is_none()
                && r.folder.is_none() => {}
        Ok(Command::Room(Room::New(mut r))) => {
            for word in r
                .goal
                .iter_mut()
                .chain(r.name.iter_mut().flatten())
                .chain(r.folder.iter_mut().flatten())
            {
                if word.starts_with(' ') {
                    word.remove(0);
                }
            }
            return Ok(Command::Room(Room::New(r)));
        }
        Ok(cmd) => return Ok(cmd),
        Err(_) if allow => bail!("Usage: strix allow <id> [once|always|role] [--rule <rule>]"),
        Err(_) => {}
    }
    println!("{}", super::HELP);
    bail!("Unknown command")
}
