//! `bubble-sign`：发布签名命令行（issue #32）。
//!
//! 子命令：
//! - `sign-string <text>`：签名 UTF-8 文本；更新清单的规范串是
//!   `version|sha256|channel`。
//! - `sign-file <path>`：签名文件原始字节；集市索引签 `index.json`。
//! - `pubkey`：输出私钥对应的公钥（用于替换应用内嵌常量）。
//! - `verify-string <text> <signature>` / `verify-file <path> <signature>`：
//!   用公钥验签，便于本地演练与集市仓库自检。
//!
//! 私钥来源按优先级：`--key` > `--key-file` > 环境变量
//! [`BUBBLETOOL_SIGNING_KEY`](bubble_tool::signing::SIGNING_KEY_ENV)。
//! 密钥支持 32 字节种子或 64 字节 keypair 的 hex/base64 文本；默认输出
//! hex 签名（`latest.json` 要求的 128 位），`--format base64|raw` 可切换。
//! 诊断信息一律走 stderr，stdout 只输出结果，便于脚本捕获。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bubble_tool::signing::{
    self, encode_signature, parse_public_key, parse_signing_key, public_key_base64, public_key_hex,
    sign_bytes, SignatureFormat, PUBLIC_KEY_ENV, SIGNING_KEY_ENV,
};

const USAGE: &str = "\
bubble-sign：气泡工具发布签名工具

用法：
  bubble-sign sign-string [选项] <文本>        签名 UTF-8 文本（\"-\" 读 stdin）
  bubble-sign sign-file   [选项] <文件>        签名文件字节（\"-\" 读 stdin）
  bubble-sign pubkey      [选项]               输出签名私钥对应的公钥
  bubble-sign verify-string [选项] <文本> <签名>
  bubble-sign verify-file   [选项] <文件> <签名>

选项：
  --key <值>          签名私钥（hex/base64；32 字节种子或 64 字节 keypair）
  --key-file <路径>   从文件读取签名私钥（去掉首尾空白）
  --pubkey <值>       验签公钥（hex/base64）
  --pubkey-file <路径>
  --format <hex|base64|raw>  签名/公钥输出格式，默认 hex
  -h, --help          显示本帮助

环境变量：
  BUBBLETOOL_SIGNING_KEY   未指定 --key/--key-file 时读取的私钥
  BUBBLETOOL_PUBLIC_KEY    验签时未指定公钥时读取的公钥

示例：
  bubble-sign pubkey --key $env:APP_SIGNING_KEY
  bubble-sign sign-string --key $env:APP_SIGNING_KEY -- \"1.0.1|<sha256>|stable\"
  bubble-sign sign-file --key $env:MARKETPLACE_SIGNING_KEY -- marketplace\\index.json
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(args) {
        Ok(invocation) => {
            if invocation.help {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            let mut stdin = std::io::stdin().lock();
            match execute(invocation.command, &invocation.options, &mut stdin) {
                Ok(output) => {
                    let mut stdout = std::io::stdout().lock();
                    if let Err(error) = stdout.write_all(&output) {
                        eprintln!("bubble-sign: 写入标准输出失败：{error}");
                        return ExitCode::FAILURE;
                    }
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("bubble-sign: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Err(error) => {
            eprintln!("bubble-sign: {error}\n");
            eprint!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    SignString(String),
    SignFile(String),
    PubKey,
    VerifyString { text: String, signature: String },
    VerifyFile { path: String, signature: String },
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    key: Option<String>,
    key_file: Option<PathBuf>,
    public_key: Option<String>,
    public_key_file: Option<PathBuf>,
    format: SignatureFormat,
}

#[derive(Debug, PartialEq, Eq)]
struct Invocation {
    command: Command,
    options: Options,
    help: bool,
}

fn parse_args(args: Vec<String>) -> Result<Invocation, String> {
    let mut iter = args.into_iter().peekable();
    let command_name = match iter.next() {
        Some(name) if name == "--help" || name == "-h" => {
            return Ok(Invocation {
                command: Command::PubKey,
                options: Options::default(),
                help: true,
            });
        }
        Some(name) => name,
        None => return Err("缺少子命令".to_owned()),
    };

    let mut options = Options::default();
    let mut positionals: Vec<String> = Vec::new();
    let mut literal = false;
    while let Some(argument) = iter.next() {
        if !literal && argument == "--" {
            literal = true;
            continue;
        }
        if !literal && argument.starts_with("--") {
            let (name, inline) = match argument.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None => (argument.clone(), None),
            };
            let mut take_value = |name: &str| -> Result<String, String> {
                match inline.clone() {
                    Some(value) => Ok(value),
                    None => iter.next().ok_or_else(|| format!("选项 {name} 缺少取值")),
                }
            };
            match name.as_str() {
                "--key" => options.key = Some(take_value("--key")?),
                "--key-file" => options.key_file = Some(PathBuf::from(take_value("--key-file")?)),
                "--pubkey" => options.public_key = Some(take_value("--pubkey")?),
                "--pubkey-file" => {
                    options.public_key_file = Some(PathBuf::from(take_value("--pubkey-file")?))
                }
                "--format" => {
                    let value = take_value("--format")?;
                    options.format = SignatureFormat::parse(&value)
                        .ok_or_else(|| format!("未知输出格式 {value}（可选 hex、base64、raw）"))?;
                }
                "--help" => {
                    return Ok(Invocation {
                        command: Command::PubKey,
                        options,
                        help: true,
                    });
                }
                other => return Err(format!("未知选项 {other}")),
            }
            continue;
        }
        if !literal && argument.starts_with('-') && argument != "-" {
            return Err(format!("未知选项 {argument}"));
        }
        positionals.push(argument);
    }

    if options.key.is_some() && options.key_file.is_some() {
        return Err("--key 与 --key-file 只能指定一个".to_owned());
    }
    if options.public_key.is_some() && options.public_key_file.is_some() {
        return Err("--pubkey 与 --pubkey-file 只能指定一个".to_owned());
    }

    let take_positionals = |expected: usize, usage: &str| -> Result<Vec<String>, String> {
        if positionals.len() != expected {
            return Err(format!(
                "参数数量不对：期望 {expected} 个（{usage}），实际 {} 个",
                positionals.len()
            ));
        }
        Ok(positionals.clone())
    };
    let command = match command_name.as_str() {
        "sign-string" => Command::SignString(
            take_positionals(1, "sign-string <文本>")?
                .pop()
                .expect("长度已检查"),
        ),
        "sign-file" => Command::SignFile(
            take_positionals(1, "sign-file <文件>")?
                .pop()
                .expect("长度已检查"),
        ),
        "pubkey" => {
            take_positionals(0, "pubkey")?;
            Command::PubKey
        }
        "verify-string" => {
            let mut values = take_positionals(2, "verify-string <文本> <签名>")?;
            let signature = values.pop().expect("长度已检查");
            let text = values.pop().expect("长度已检查");
            Command::VerifyString { text, signature }
        }
        "verify-file" => {
            let mut values = take_positionals(2, "verify-file <文件> <签名>")?;
            let signature = values.pop().expect("长度已检查");
            let path = values.pop().expect("长度已检查");
            Command::VerifyFile { path, signature }
        }
        other => return Err(format!("未知子命令 {other}")),
    };
    Ok(Invocation {
        command,
        options,
        help: false,
    })
}

fn execute(command: Command, options: &Options, stdin: &mut dyn Read) -> Result<Vec<u8>, String> {
    match command {
        Command::SignString(text) => {
            let bytes = if text == "-" {
                read_stdin_text(stdin)?
            } else {
                text.into_bytes()
            };
            sign_output(options, &bytes)
        }
        Command::SignFile(path) => {
            let bytes = read_input(&path, stdin)?;
            sign_output(options, &bytes)
        }
        Command::PubKey => {
            let key = resolve_signing_key(options)?;
            let encoded = match options.format {
                SignatureFormat::Hex => public_key_hex(&key).into_bytes(),
                SignatureFormat::Base64 => public_key_base64(&key).into_bytes(),
                SignatureFormat::Raw => key.verifying_key().to_bytes().to_vec(),
            };
            Ok(with_newline(encoded, options.format))
        }
        Command::VerifyString { text, signature } => {
            let key = resolve_public_key(options)?;
            signing::verify_bytes(&key, text.as_bytes(), &signature)
                .map_err(|error| error.to_string())?;
            Ok("签名有效\n".as_bytes().to_vec())
        }
        Command::VerifyFile { path, signature } => {
            let key = resolve_public_key(options)?;
            let bytes = read_input(&path, stdin)?;
            signing::verify_bytes(&key, &bytes, &signature).map_err(|error| error.to_string())?;
            Ok("签名有效\n".as_bytes().to_vec())
        }
    }
}

fn sign_output(options: &Options, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let key = resolve_signing_key(options)?;
    let signature = sign_bytes(&key, bytes);
    let encoded = encode_signature(&signature, options.format);
    Ok(with_newline(encoded, options.format))
}

fn with_newline(mut bytes: Vec<u8>, format: SignatureFormat) -> Vec<u8> {
    if format != SignatureFormat::Raw {
        bytes.push(b'\n');
    }
    bytes
}

fn resolve_signing_key(options: &Options) -> Result<ed25519_dalek::SigningKey, String> {
    let text = resolve_secret(
        options.key.as_deref(),
        options.key_file.as_deref(),
        SIGNING_KEY_ENV,
    )?
    .ok_or_else(|| {
        format!("缺少签名私钥：用 --key/--key-file 指定，或设置环境变量 {SIGNING_KEY_ENV}")
    })?;
    parse_signing_key(&text).map_err(|error| error.to_string())
}

fn resolve_public_key(options: &Options) -> Result<ed25519_dalek::VerifyingKey, String> {
    if let Some(text) = resolve_secret(
        options.public_key.as_deref(),
        options.public_key_file.as_deref(),
        PUBLIC_KEY_ENV,
    )? {
        return parse_public_key(&text).map_err(|error| error.to_string());
    }
    if let Some(text) = resolve_secret(
        options.key.as_deref(),
        options.key_file.as_deref(),
        SIGNING_KEY_ENV,
    )? {
        let key = parse_signing_key(&text).map_err(|error| error.to_string())?;
        return Ok(key.verifying_key());
    }
    Err(format!(
        "缺少验签公钥：用 --pubkey/--pubkey-file 指定，或设置环境变量 {PUBLIC_KEY_ENV}；\
         也可以直接传 --key 由私钥推导"
    ))
}

fn resolve_secret(
    explicit: Option<&str>,
    file: Option<&Path>,
    env_name: &str,
) -> Result<Option<String>, String> {
    if let Some(value) = explicit {
        if value.trim().is_empty() {
            return Err("密钥参数为空".to_owned());
        }
        return Ok(Some(value.to_owned()));
    }
    if let Some(path) = file {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("读取密钥文件 {} 失败：{error}", path.display()))?;
        if text.trim().is_empty() {
            return Err(format!("密钥文件 {} 为空", path.display()));
        }
        return Ok(Some(text));
    }
    match std::env::var(env_name) {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        _ => Ok(None),
    }
}

fn read_input(path: &str, stdin: &mut dyn Read) -> Result<Vec<u8>, String> {
    if path == "-" {
        let mut bytes = Vec::new();
        stdin
            .read_to_end(&mut bytes)
            .map_err(|error| format!("读取标准输入失败：{error}"))?;
        Ok(bytes)
    } else {
        std::fs::read(path).map_err(|error| format!("读取 {path} 失败：{error}"))
    }
}

fn read_stdin_text(stdin: &mut dyn Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    stdin
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读取标准输入失败：{error}"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicU64, Ordering};

    const TEST_SEED_HEX: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
    const TEST_PUBKEY_HEX: &str =
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    fn parse(args: &[&str]) -> Result<Invocation, String> {
        parse_args(args.iter().map(|value| (*value).to_owned()).collect())
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bubble-sign-test-{}-{}-{tag}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        dir
    }

    #[test]
    fn parses_sign_commands_with_options_and_literal_separator() {
        let invocation = parse(&[
            "sign-string",
            "--key",
            TEST_SEED_HEX,
            "--format",
            "base64",
            "--",
            "-not-an-option",
        ])
        .expect("解析");
        assert_eq!(
            invocation.command,
            Command::SignString("-not-an-option".to_owned())
        );
        assert_eq!(invocation.options.format, SignatureFormat::Base64);

        let invocation = parse(&["sign-file", "--key=abc", "index.json"]).expect("内联取值");
        assert_eq!(
            invocation.command,
            Command::SignFile("index.json".to_owned())
        );
        assert_eq!(invocation.options.key.as_deref(), Some("abc"));

        let invocation = parse(&["verify-file", "index.json", "abcd"]).expect("验签参数");
        assert!(matches!(invocation.command, Command::VerifyFile { .. }));
    }

    #[test]
    fn rejects_unknown_or_missing_arguments() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["nope"]).is_err());
        assert!(parse(&["sign-string"]).is_err());
        assert!(parse(&["pubkey", "extra"]).is_err());
        assert!(parse(&["sign-file", "--nope", "x"]).is_err());
        assert!(parse(&["sign-file", "--format", "yaml", "x"]).is_err());
        assert!(parse(&["sign-file", "--key", "a", "--key-file", "b", "x"]).is_err());
        assert!(parse(&["verify-string", "only-text"]).is_err());
    }

    #[test]
    fn pubkey_matches_the_rfc8032_known_answer() {
        let output = execute(
            Command::PubKey,
            &Options {
                key: Some(TEST_SEED_HEX.to_owned()),
                ..Options::default()
            },
            &mut Cursor::new(Vec::new()),
        )
        .expect("导出公钥");
        assert_eq!(
            String::from_utf8(output).expect("文本"),
            format!("{TEST_PUBKEY_HEX}\n")
        );
    }

    #[test]
    fn sign_string_then_verify_string_roundtrip() {
        let options = Options {
            key: Some(TEST_SEED_HEX.to_owned()),
            ..Options::default()
        };
        let canonical =
            "1.0.1|abababababababababababababababababababababababababababababababab|stable";
        let output = execute(
            Command::SignString(canonical.to_owned()),
            &options,
            &mut Cursor::new(Vec::new()),
        )
        .expect("签名");
        let signature = String::from_utf8(output).expect("文本").trim().to_owned();
        assert_eq!(signature.len(), 128);

        let verify = execute(
            Command::VerifyString {
                text: canonical.to_owned(),
                signature: signature.clone(),
            },
            &Options {
                public_key: Some(TEST_PUBKEY_HEX.to_owned()),
                ..Options::default()
            },
            &mut Cursor::new(Vec::new()),
        )
        .expect("验签");
        assert_eq!(String::from_utf8(verify).expect("文本"), "签名有效\n");

        let error = execute(
            Command::VerifyString {
                text: "tampered".to_owned(),
                signature,
            },
            &Options {
                public_key: Some(TEST_PUBKEY_HEX.to_owned()),
                ..Options::default()
            },
            &mut Cursor::new(Vec::new()),
        )
        .expect_err("篡改必须失败");
        assert!(error.contains("签名"));
    }

    #[test]
    fn signs_and_verifies_files_in_base64() {
        let dir = temp_dir("file");
        let path = dir.join("index.json");
        std::fs::write(&path, b"{\"schema\":1}").expect("写索引");
        let options = Options {
            key: Some(TEST_SEED_HEX.to_owned()),
            format: SignatureFormat::Base64,
            ..Options::default()
        };
        let output = execute(
            Command::SignFile(path.display().to_string()),
            &options,
            &mut Cursor::new(Vec::new()),
        )
        .expect("签名文件");
        let signature = String::from_utf8(output).expect("文本").trim().to_owned();
        assert!(base64_looks_valid(&signature));

        execute(
            Command::VerifyFile {
                path: path.display().to_string(),
                signature: signature.clone(),
            },
            &Options {
                public_key: Some(TEST_PUBKEY_HEX.to_owned()),
                ..Options::default()
            },
            &mut Cursor::new(Vec::new()),
        )
        .expect("验签文件");

        std::fs::write(&path, b"{\"schema\":2}").expect("改索引");
        assert!(execute(
            Command::VerifyFile {
                path: path.display().to_string(),
                signature,
            },
            &Options {
                public_key: Some(TEST_PUBKEY_HEX.to_owned()),
                ..Options::default()
            },
            &mut Cursor::new(Vec::new()),
        )
        .is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn sign_string_reads_stdin_and_raw_format_has_no_newline() {
        let mut stdin = Cursor::new(b"payload".to_vec());
        let output = execute(
            Command::SignString("-".to_owned()),
            &Options {
                key: Some(TEST_SEED_HEX.to_owned()),
                format: SignatureFormat::Raw,
                ..Options::default()
            },
            &mut stdin,
        )
        .expect("从 stdin 签名");
        assert_eq!(output.len(), 64);
    }

    #[test]
    fn missing_key_is_reported_with_the_environment_variable() {
        let error = execute(
            Command::SignString("x".to_owned()),
            &Options::default(),
            &mut Cursor::new(Vec::new()),
        )
        .expect_err("缺少私钥");
        assert!(error.contains(SIGNING_KEY_ENV));
        assert!(!error.contains("密钥内容"));
    }

    #[test]
    fn help_is_available_without_a_command() {
        assert!(parse(&["--help"]).expect("帮助").help);
        assert!(parse(&["sign-string", "--help"]).expect("帮助").help);
    }

    fn base64_looks_valid(text: &str) -> bool {
        use base64::Engine;
        let engine = base64::engine::general_purpose::STANDARD;
        text.len() == 88 && engine.decode(text).is_ok()
    }
}
