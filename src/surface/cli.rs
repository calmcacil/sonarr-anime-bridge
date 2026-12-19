use std::{env, time::Duration};

use super::{
    config::{parse_bool, port},
    wire::{cut_equals, quote},
};

pub async fn cli(version: &str) -> Option<u8> {
    let mut args = env::args_os();
    let program = args.next().unwrap_or_default();
    let program = program.to_string_lossy();
    let mut show_version = false;
    let mut healthcheck = false;
    for arg in args {
        let raw = arg.as_encoded_bytes();
        if raw == b"--" || raw == b"-" || !raw.starts_with(b"-") {
            break;
        }
        let flag = raw.strip_prefix(b"--").unwrap_or(&raw[1..]);
        if flag.starts_with(b"-") || flag.starts_with(b"=") {
            eprintln!("bad flag syntax: {}", arg.to_string_lossy());
            usage(&program);
            return Some(2);
        }
        let (name, value) = cut_equals(flag).map_or((flag, None), |(n, v)| (n, Some(v)));
        let target = match name {
            b"version" => &mut show_version,
            b"healthcheck" => &mut healthcheck,
            b"h" | b"help" => {
                usage(&program);
                return Some(0);
            }
            _ => {
                eprintln!(
                    "flag provided but not defined: -{}",
                    String::from_utf8_lossy(name)
                );
                usage(&program);
                return Some(2);
            }
        };
        *target = match value {
            None => true,
            Some(value) => match parse_bool(value) {
                Some(value) => value,
                None => {
                    eprintln!(
                        "invalid boolean value {} for -{}: parse error",
                        quote(value),
                        String::from_utf8_lossy(name)
                    );
                    usage(&program);
                    return Some(2);
                }
            },
        };
    }
    if show_version {
        println!("{version}");
        return Some(0);
    }
    if healthcheck {
        if let Err(error) = check_health().await {
            eprintln!("healthcheck: {error}");
            return Some(1);
        }
        return Some(0);
    }
    None
}

fn usage(program: &str) {
    eprintln!(
        "Usage of {program}:\n  -healthcheck\n    \trun container healthcheck\n  -version\n    \tprint version and exit"
    );
}

async fn check_health() -> anyhow::Result<()> {
    let client = crate::http_client::builder()?
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .build()?;
    let url = format!("http://127.0.0.1:{}/health", port(false));
    let mut response = client.get(url).send().await.map_err(|error| {
        let mut detail = error.to_string();
        let mut source = std::error::Error::source(&error);
        while let Some(cause) = source {
            detail.push_str(": ");
            detail.push_str(&cause.to_string());
            source = cause.source();
        }
        anyhow::anyhow!(detail)
    })?;
    let status = response.status().as_u16();
    while let Ok(Some(_)) = response.chunk().await {}
    if status != 200 {
        anyhow::bail!("unexpected status {status}");
    }
    Ok(())
}
