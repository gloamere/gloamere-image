//! Per-extension settings state; registry writes are supplied by the caller.

#[derive(Clone, Debug)]
pub struct Choice {
    pub extension: &'static str,
    pub selected: bool,
    pub registered: bool,
    pub foreign: bool,
    pub result: Option<Result<(), String>>,
}

pub fn apply(choices: &mut [Choice], mut write: impl FnMut(&str, bool) -> Result<(), String>) {
    for choice in choices {
        if choice.selected == choice.registered {
            continue;
        }
        let result = write(choice.extension, choice.selected);
        if result.is_ok() {
            choice.registered = choice.selected;
            choice.foreign = false;
        }
        choice.result = Some(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_choices_keep_successes_and_allow_failed_rows_to_retry() {
        let mut choices = vec![
            Choice {
                extension: ".psd",
                selected: true,
                registered: false,
                foreign: true,
                result: None,
            },
            Choice {
                extension: ".psb",
                selected: true,
                registered: false,
                foreign: false,
                result: None,
            },
            Choice {
                extension: ".tga",
                selected: false,
                registered: true,
                foreign: false,
                result: None,
            },
        ];
        apply(&mut choices, |extension, _| {
            if extension == ".psb" {
                Err("access denied".into())
            } else {
                Ok(())
            }
        });
        assert!(choices[0].registered && !choices[0].foreign);
        assert!(!choices[1].registered && choices[1].selected);
        assert_eq!(choices[1].result, Some(Err("access denied".into())));
        assert!(!choices[2].registered);
        apply(&mut choices, |_, _| Ok(()));
        assert!(choices[1].registered);
        assert_eq!(choices[1].result, Some(Ok(())));
    }

    #[test]
    fn unselected_foreign_handlers_are_never_written() {
        let mut choices = [Choice {
            extension: ".psd",
            selected: false,
            registered: false,
            foreign: true,
            result: None,
        }];
        apply(&mut choices, |_, _| {
            panic!("an unchanged foreign handler must not be written")
        });
        assert!(choices[0].foreign);
        assert!(choices[0].result.is_none());
    }
}
