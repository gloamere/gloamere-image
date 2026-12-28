//! Command protocol for driving the viewer from a test harness.
//!
//! GuoheView exposes a line-based command server so an external script can click a
//! widget, open a menu by path, take a screenshot and read the image view's state
//! back. Our UI is `egui`, where the same thing is possible — synthesise `RawInput`,
//! read the `AccessKit` tree, read back textures — but only if the commands have a
//! stable, testable grammar. That grammar is this module.
//!
//! Pure `std`. No pipe, no window, no egui: parsing and response formatting are the
//! parts that must be exhaustive and boring, so they are separated from the plumbing
//! that can only be exercised on a live desktop.

pub mod input;
#[cfg(windows)]
pub mod pipe;

/// One instruction from the harness.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Tree,
    Widget(String),
    Click(String),
    ClickAt(f32, f32),
    Wheel { id: String, delta: f32 },
    Key(String),
    Type(String),
    MoveTo(f32, f32),
    Pointer { x: f32, y: f32, pressed: bool },
    MenuPath(Vec<usize>),
    State(String),
    Screenshot(String),
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    Empty,
    UnknownVerb(String),
    MissingArgument(&'static str),
    TooManyArguments,
    BadNumber(String),
    BadPath(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "空命令"),
            Self::UnknownVerb(verb) => write!(f, "未知命令：{verb}"),
            Self::MissingArgument(name) => write!(f, "缺少参数：{name}"),
            Self::TooManyArguments => write!(f, "参数过多"),
            Self::BadNumber(value) => write!(f, "数字格式无效：{value}"),
            Self::BadPath(value) => write!(f, "菜单路径无效：{value}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Parse one line. Quoting is not special: a widget id containing a space is a bug we
/// would rather surface as a parse error than support silently.
pub fn parse(line: &str) -> Result<Command, ParseError> {
    let line = line.trim_end_matches(['\r', '\n']).trim();
    if line.is_empty() {
        return Err(ParseError::Empty);
    }
    let mut parts = line.split_whitespace();
    let verb = parts.next().expect("non-empty line has a verb");
    let mut args: Vec<&str> = parts.collect();
    match verb {
        "tree" | "quit" => {
            expect_none(&args)?;
            Ok(if verb == "tree" {
                Command::Tree
            } else {
                Command::Quit
            })
        }
        "widget" | "click" | "state" => {
            let id = one(&mut args, "id")?;
            // A stray argument means the harness and the probe disagree about the
            // grammar; dropping it silently would hide that.
            expect_none(&args)?;
            Ok(match verb {
                "widget" => Command::Widget(id),
                "click" => Command::Click(id),
                _ => Command::State(id),
            })
        }
        "key" => {
            let key = one(&mut args, "key")?;
            expect_none(&args)?;
            Ok(Command::Key(key))
        }
        "type" => {
            // `type` takes the rest of the line verbatim so spaces survive.
            let text = after_verb(line, "type");
            if text.is_empty() {
                return Err(ParseError::MissingArgument("text"));
            }
            Ok(Command::Type(text))
        }
        "screenshot" => {
            let path = one(&mut args, "path")?;
            expect_none(&args)?;
            Ok(Command::Screenshot(path))
        }
        "menu" => {
            let path = one(&mut args, "path")?;
            expect_none(&args)?;
            Ok(Command::MenuPath(parse_path(&path)?))
        }
        "click_at" | "move" | "press" | "release" => {
            let x = number(&mut args, "x")?;
            let y = number(&mut args, "y")?;
            expect_none(&args)?;
            Ok(if verb == "click_at" {
                Command::ClickAt(x, y)
            } else if matches!(verb, "press" | "release") {
                Command::Pointer {
                    x,
                    y,
                    pressed: verb == "press",
                }
            } else {
                Command::MoveTo(x, y)
            })
        }
        "wheel" => {
            let id = one(&mut args, "id")?;
            let delta = number(&mut args, "delta")?;
            expect_none(&args)?;
            Ok(Command::Wheel { id, delta })
        }
        other => Err(ParseError::UnknownVerb(other.to_string())),
    }
}

fn one(args: &mut Vec<&str>, name: &'static str) -> Result<String, ParseError> {
    let value = args
        .first()
        .ok_or(ParseError::MissingArgument(name))?
        .to_string();
    args.remove(0);
    Ok(value)
}

fn number(args: &mut Vec<&str>, name: &'static str) -> Result<f32, ParseError> {
    let raw = args
        .first()
        .ok_or(ParseError::MissingArgument(name))?
        .to_string();
    args.remove(0);
    raw.parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or(ParseError::BadNumber(raw))
}

fn expect_none(args: &[&str]) -> Result<(), ParseError> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(ParseError::TooManyArguments)
    }
}

fn after_verb(line: &str, verb: &str) -> String {
    line[verb.len()..].trim_start().to_string()
}

/// `menu 0/2/1` addresses a menu by index path, which stays stable when labels are
/// translated.
pub fn parse_path(value: &str) -> Result<Vec<usize>, ParseError> {
    if value.is_empty() {
        return Err(ParseError::BadPath(value.to_string()));
    }
    value
        .split('/')
        .map(|part| {
            part.parse::<usize>()
                .map_err(|_| ParseError::BadPath(value.to_string()))
        })
        .collect()
}

/// Minimal JSON string escaping for responses; enough for ids, paths and messages.
pub fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbs_without_arguments_reject_extras() {
        assert_eq!(parse("tree"), Ok(Command::Tree));
        assert_eq!(parse("  tree \r\n"), Ok(Command::Tree));
        assert_eq!(parse("quit"), Ok(Command::Quit));
        assert_eq!(parse("tree now"), Err(ParseError::TooManyArguments));
    }

    #[test]
    fn id_verbs_require_exactly_one_argument() {
        assert_eq!(parse("click zoom_in"), Ok(Command::Click("zoom_in".into())));
        assert_eq!(parse("click"), Err(ParseError::MissingArgument("id")));
        assert_eq!(parse("click a b"), Err(ParseError::TooManyArguments));
        assert_eq!(parse("state viewer"), Ok(Command::State("viewer".into())));
        assert_eq!(
            parse("widget toolbar"),
            Ok(Command::Widget("toolbar".into()))
        );
        assert_eq!(parse("key enter"), Ok(Command::Key("enter".into())));
        assert_eq!(
            parse("screenshot a.png"),
            Ok(Command::Screenshot("a.png".into()))
        );
        assert_eq!(parse("key a b"), Err(ParseError::TooManyArguments));
    }

    #[test]
    fn coordinates_must_be_finite_numbers() {
        assert_eq!(parse("click_at 10 20.5"), Ok(Command::ClickAt(10.0, 20.5)));
        assert_eq!(parse("move 0 -4"), Ok(Command::MoveTo(0.0, -4.0)));
        assert_eq!(parse("click_at 10"), Err(ParseError::MissingArgument("y")));
        assert_eq!(
            parse("click_at 10 abc"),
            Err(ParseError::BadNumber("abc".into()))
        );
        assert_eq!(
            parse("click_at inf 1"),
            Err(ParseError::BadNumber("inf".into())),
            "a non-finite coordinate must not reach the UI"
        );
        assert_eq!(parse("click_at 1 2 3"), Err(ParseError::TooManyArguments));
    }

    #[test]
    fn typed_text_keeps_its_spaces() {
        assert_eq!(
            parse("type 你好 world"),
            Ok(Command::Type("你好 world".into()))
        );
        assert_eq!(parse("type   padded"), Ok(Command::Type("padded".into())));
        assert_eq!(parse("type"), Err(ParseError::MissingArgument("text")));
    }

    #[test]
    fn menu_paths_are_index_based() {
        assert_eq!(parse("menu 0"), Ok(Command::MenuPath(vec![0])));
        assert_eq!(parse("menu 1/3/0"), Ok(Command::MenuPath(vec![1, 3, 0])));
        assert_eq!(parse("menu 1/x"), Err(ParseError::BadPath("1/x".into())));
        assert_eq!(parse("menu 1/"), Err(ParseError::BadPath("1/".into())));
    }

    #[test]
    fn unknown_verbs_and_empty_lines_are_reported() {
        assert_eq!(parse(""), Err(ParseError::Empty));
        assert_eq!(parse("   \r\n"), Err(ParseError::Empty));
        assert_eq!(
            parse("frobnicate"),
            Err(ParseError::UnknownVerb("frobnicate".into()))
        );
    }

    #[test]
    fn wheel_needs_an_id_and_a_delta() {
        assert_eq!(
            parse("wheel viewer -120"),
            Ok(Command::Wheel {
                id: "viewer".into(),
                delta: -120.0
            })
        );
        assert_eq!(
            parse("wheel viewer"),
            Err(ParseError::MissingArgument("delta"))
        );
    }

    #[test]
    fn responses_escape_control_characters_and_quotes() {
        assert_eq!(escape("a\"b"), "\"a\\\"b\"");
        assert_eq!(escape("C:\\temp"), "\"C:\\\\temp\"");
        assert_eq!(escape("line\nbreak"), "\"line\\nbreak\"");
        assert_eq!(escape("\u{1}"), "\"\\u0001\"");
        assert_eq!(escape("中文"), "\"中文\"");
    }
}
