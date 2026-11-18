use crate::config::validate_label;
use crate::magnet::looks_like_magnet;
use crate::paths::validate_folder_name;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct AddOptions {
    pub magnet: Option<String>,
    pub folder: Option<String>,
    pub labels: Vec<String>,
    pub paused: bool,
}

pub fn tokenize(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut quote = None;
    let mut has_content = false;

    while let Some(character) = chars.next() {
        match quote {
            Some(quote_character) => {
                if character == '\\' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else if character == quote_character {
                    quote = None;
                } else {
                    current.push(character);
                }
            }
            None => {
                if character.is_whitespace() {
                    if has_content {
                        tokens.push(std::mem::take(&mut current));
                        has_content = false;
                    }
                } else if character == '\'' || character == '"' {
                    quote = Some(character);
                    has_content = true;
                } else if character == '\\' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                    has_content = true;
                } else {
                    current.push(character);
                    has_content = true;
                }
            }
        }
    }

    if let Some(quote) = quote {
        return Err(format!("unclosed {quote} quote"));
    }
    if has_content {
        tokens.push(current);
    }

    Ok(tokens)
}

pub fn parse_add_options(args: &str) -> Result<AddOptions, String> {
    let tokens = tokenize(args)?;
    let mut options = AddOptions::default();
    let mut index = 0;

    while index < tokens.len() {
        let token = &tokens[index];

        if token == "--paused" {
            options.paused = true;
            index += 1;
            continue;
        }

        if let Some(value) = token
            .strip_prefix("--dir=")
            .or_else(|| token.strip_prefix("--folder="))
        {
            set_folder(&mut options, value)?;
            index += 1;
            continue;
        }

        if let Some(value) = token.strip_prefix("--label=") {
            add_label(&mut options, value)?;
            index += 1;
            continue;
        }

        match token.as_str() {
            "--dir" | "--folder" => {
                index += 1;
                let value = tokens
                    .get(index)
                    .ok_or_else(|| "missing value after --dir".to_owned())?;
                set_folder(&mut options, value)?;
            }
            "--label" => {
                index += 1;
                let value = tokens
                    .get(index)
                    .ok_or_else(|| "missing value after --label".to_owned())?;
                add_label(&mut options, value)?;
            }
            other if other.starts_with("--") => {
                return Err(format!("unknown option {other:?}"));
            }
            other => {
                if options.magnet.is_some() {
                    return Err("only one magnet link is allowed".to_owned());
                }
                if !looks_like_magnet(other) {
                    return Err(format!("unexpected argument {other:?}"));
                }
                options.magnet = Some(other.to_owned());
            }
        }

        index += 1;
    }

    Ok(options)
}

fn set_folder(options: &mut AddOptions, value: &str) -> Result<(), String> {
    validate_folder_name(value).map_err(|error| error.to_string())?;
    options.folder = Some(value.to_owned());
    Ok(())
}

fn add_label(options: &mut AddOptions, value: &str) -> Result<(), String> {
    let label = validate_label(value).map_err(|error| error.to_string())?;
    if !options.labels.contains(&label) {
        options.labels.push(label);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAGNET: &str = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn tokenizes_quotes_and_escapes() {
        assert_eq!(
            tokenize(r#"--dir "Serie TV" --label 'my label'"#).unwrap(),
            vec!["--dir", "Serie TV", "--label", "my label"]
        );
        assert_eq!(
            tokenize(r#"one two\ three"#).unwrap(),
            vec!["one", "two three"]
        );
        assert!(tokenize("\"unclosed").is_err());
    }

    #[test]
    fn parses_magnet_and_flags() {
        let options = parse_add_options(&format!(
            "{MAGNET} --dir Movies --label 4k --label 4k --paused"
        ))
        .unwrap();
        assert_eq!(options.magnet.as_deref(), Some(MAGNET));
        assert_eq!(options.folder.as_deref(), Some("Movies"));
        assert_eq!(options.labels, vec!["4k"]);
        assert!(options.paused);
    }

    #[test]
    fn parses_equals_syntax() {
        let options =
            parse_add_options(&format!("{MAGNET} --dir=\"Serie TV\" --label=tv")).unwrap();
        assert_eq!(options.folder.as_deref(), Some("Serie TV"));
        assert_eq!(options.labels, vec!["tv"]);
    }

    #[test]
    fn rejects_unsafe_folders() {
        for folder in ["/usr/bin", "../escape", "a/b", ".hidden"] {
            let result = parse_add_options(&format!("{MAGNET} --dir {folder}"));
            assert!(result.is_err(), "{folder}");
        }
    }

    #[test]
    fn rejects_bad_options() {
        assert!(parse_add_options(&format!("{MAGNET} --dir")).is_err());
        assert!(parse_add_options(&format!("{MAGNET} --unknown x")).is_err());
        assert!(parse_add_options("--paused").unwrap().magnet.is_none());
        assert!(parse_add_options(&format!("{MAGNET} {MAGNET}")).is_err());
        assert!(parse_add_options("https://example.com/file.torrent").is_err());
    }
}
