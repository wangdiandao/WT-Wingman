use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Severity of a localization entry validation issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocValidationSeverity {
    /// Structural error likely to break in-game rendering or formatting.
    Error,
    /// Potential mismatch that should be reviewed by the translator.
    Warning,
}

/// Specific category of a localization validation issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocValidationKind {
    /// An opening `<color=...>` tag was never closed with `</color>`.
    UnclosedColorTag { tag: String },
    /// A closing `</color>` tag appeared without a matching opening `<color=...>`.
    StrayClosingColorTag,
    /// A `<color=...>` tag contained an invalid hex color or theme variable value.
    InvalidColorFormat { raw: String },
    /// A formatting placeholder present in the base text is missing (or appears fewer times) in
    /// the edited text.
    MissingPlaceholder {
        token: String,
        expected: usize,
        actual: usize,
    },
    /// A formatting placeholder appears more times in the edited text than in the base text.
    ExtraPlaceholder {
        token: String,
        expected: usize,
        actual: usize,
    },
}

/// Single validation diagnostic produced by [`validate_loc_entry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocValidationIssue {
    pub kind: LocValidationKind,
    pub severity: LocValidationSeverity,
    pub message: String,
}

/// Validates an edited War Thunder localization string against its official `base_value`.
///
/// Checks:
/// 1. Balanced `<color=...>` / `</color>` tags (unclosed opening tags, stray closing tags, and
///    invalid hex color formats).
/// 2. Placeholder parity between `base_value` and `edited_value` for `{name}` brace tokens and
///    printf-style `%s`, `%d`, `%f`, `%.Nf` tokens (reporting missing or extra placeholders).
pub fn validate_loc_entry(base_value: &str, edited_value: &str) -> Vec<LocValidationIssue> {
    let mut issues = Vec::new();
    validate_color_tags(edited_value, &mut issues);
    validate_placeholder_parity(base_value, edited_value, &mut issues);
    issues
}

/// Extracts color values from `<color=...>` tags in `text` (e.g. `"#ff0000"`, `"#00ff0080"`,
/// `"@activeTextColor"`) in first-seen order without duplicates, so UI editors can render
/// inline color swatches.
pub fn extract_color_tags(text: &str) -> Vec<String> {
    let mut colors = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'<'
            && starts_with_ignore_ascii_case(&bytes[i..], b"<color=")
            && let Some(rel_end) = text[i..].find('>')
        {
            let value = text[i + 7..i + rel_end].trim();
            if is_valid_color_value(value) && !colors.iter().any(|c: &String| c == value) {
                colors.push(value.to_string());
            }
            i += rel_end + 1;
            continue;
        }
        i += 1;
    }

    colors
}

fn validate_color_tags(text: &str, issues: &mut Vec<LocValidationIssue>) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut open_stack: Vec<String> = Vec::new();

    while i < len {
        if bytes[i] == b'<' {
            if starts_with_ignore_ascii_case(&bytes[i..], b"<color=") {
                if let Some(rel_end) = text[i..].find('>') {
                    let full_tag = &text[i..=i + rel_end];
                    let raw_value = text[i + 7..i + rel_end].trim();
                    if !is_valid_color_value(raw_value) {
                        issues.push(LocValidationIssue {
                            kind: LocValidationKind::InvalidColorFormat {
                                raw: raw_value.to_string(),
                            },
                            severity: LocValidationSeverity::Error,
                            message: format!(
                                "invalid color format `{raw_value}` in `{full_tag}` (expected #RGB, #RRGGBB, #AARRGGBB, or @themeColor)"
                            ),
                        });
                    }
                    open_stack.push(full_tag.to_string());
                    i += rel_end + 1;
                    continue;
                } else {
                    let tail = &text[i..];
                    issues.push(LocValidationIssue {
                        kind: LocValidationKind::UnclosedColorTag {
                            tag: tail.to_string(),
                        },
                        severity: LocValidationSeverity::Error,
                        message: format!("malformed unclosed color tag `{tail}`"),
                    });
                    break;
                }
            } else if starts_with_ignore_ascii_case(&bytes[i..], b"</color>") {
                if open_stack.pop().is_none() {
                    issues.push(LocValidationIssue {
                        kind: LocValidationKind::StrayClosingColorTag,
                        severity: LocValidationSeverity::Error,
                        message: "stray closing `</color>` tag without a matching `<color=...>`"
                            .to_string(),
                    });
                }
                i += 8;
                continue;
            }
        }
        i += 1;
    }

    for unclosed in open_stack {
        issues.push(LocValidationIssue {
            kind: LocValidationKind::UnclosedColorTag {
                tag: unclosed.clone(),
            },
            severity: LocValidationSeverity::Error,
            message: format!("unclosed color tag `{unclosed}` (missing `</color>`)"),
        });
    }
}

fn is_valid_color_value(val: &str) -> bool {
    if let Some(hex) = val.strip_prefix('#') {
        return matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    if let Some(var) = val.strip_prefix('@') {
        return !var.is_empty()
            && var
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    }
    false
}

fn validate_placeholder_parity(
    base_value: &str,
    edited_value: &str,
    issues: &mut Vec<LocValidationIssue>,
) {
    let base_counts = count_placeholders(base_value);
    let edited_counts = count_placeholders(edited_value);

    for (token, &expected) in &base_counts {
        let actual = edited_counts.get(token).copied().unwrap_or(0);
        if actual < expected {
            issues.push(LocValidationIssue {
                kind: LocValidationKind::MissingPlaceholder {
                    token: token.clone(),
                    expected,
                    actual,
                },
                severity: LocValidationSeverity::Error,
                message: format!(
                    "missing placeholder `{token}` (expected {expected}, found {actual})"
                ),
            });
        }
    }

    for (token, &actual) in &edited_counts {
        let expected = base_counts.get(token).copied().unwrap_or(0);
        if actual > expected {
            issues.push(LocValidationIssue {
                kind: LocValidationKind::ExtraPlaceholder {
                    token: token.clone(),
                    expected,
                    actual,
                },
                severity: LocValidationSeverity::Warning,
                message: format!(
                    "extra placeholder `{token}` (expected {expected}, found {actual})"
                ),
            });
        }
    }
}

fn count_placeholders(text: &str) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        // 1. Brace placeholders: `{name}`
        if bytes[i] == b'{' {
            let mut j = i + 1;
            let mut valid = false;
            while j < len && j - i <= 64 {
                match bytes[j] {
                    b'}' => {
                        valid = j > i + 1;
                        break;
                    }
                    b'{' | b'\n' | b'\r' => break,
                    _ => j += 1,
                }
            }
            if valid {
                let token = &text[i..=j];
                *counts.entry(token.to_string()).or_default() += 1;
                i = j + 1;
                continue;
            }
        }

        // 2. Printf-style placeholders: `%s`, `%d`, `%f`, `%.Nf` (skipping escaped `%%`)
        if bytes[i] == b'%' && i + 1 < len {
            let next = bytes[i + 1];
            if next == b'%' {
                i += 2;
                continue;
            }
            if matches!(next, b's' | b'd' | b'f') {
                let token = &text[i..i + 2];
                *counts.entry(token.to_string()).or_default() += 1;
                i += 2;
                continue;
            }
            if next == b'.' {
                let mut j = i + 2;
                let digits_start = j;
                while j < len && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > digits_start && j < len && bytes[j] == b'f' {
                    let token = &text[i..=j];
                    *counts.entry(token.to_string()).or_default() += 1;
                    i = j + 1;
                    continue;
                }
            }
        }

        i += 1;
    }

    counts
}

#[inline]
fn starts_with_ignore_ascii_case(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.len() >= needle.len() && haystack[..needle.len()].eq_ignore_ascii_case(needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_entry_with_balanced_colors_and_matching_placeholders_has_no_issues() {
        let base = "<color=#ff8800>{player}</color> dealt %.1f dmg (%d hits) to %s";
        let edited = "<color=#00ff00aa>{player}</color> 对 %s 造成 %.1f 点伤害（%d 次命中）";
        let issues = validate_loc_entry(base, edited);
        assert!(issues.is_empty(), "expected no issues, got {issues:?}");
    }

    #[test]
    fn detects_unclosed_stray_and_invalid_color_tags() {
        let issues = validate_loc_entry(
            "Hit",
            "<color=#ff0000>Hit <color=#zzzzzz>bad</color>",
        );
        assert!(issues.iter().any(|i| matches!(
            &i.kind,
            LocValidationKind::InvalidColorFormat { raw } if raw == "#zzzzzz"
        )));
        assert!(issues.iter().any(|i| matches!(
            &i.kind,
            LocValidationKind::UnclosedColorTag { tag } if tag == "<color=#ff0000>"
        )));

        let stray = validate_loc_entry("Hit", "Hit</color>");
        assert_eq!(stray.len(), 1);
        assert_eq!(stray[0].kind, LocValidationKind::StrayClosingColorTag);

        let malformed = validate_loc_entry("Hit", "Hit <color=#ff0000");
        assert_eq!(malformed.len(), 1);
        assert!(matches!(
            malformed[0].kind,
            LocValidationKind::UnclosedColorTag { .. }
        ));
    }

    #[test]
    fn accepts_wt_theme_color_variables_and_3_6_8_hex_formats() {
        let text = "<color=@activeTextColor>A</color> <color=#f0a>B</color> <color=#112233>C</color> <color=#11223344>D</color>";
        assert!(validate_loc_entry("A B C D", text).is_empty());
        assert_eq!(
            extract_color_tags(text),
            vec!["@activeTextColor", "#f0a", "#112233", "#11223344"]
        );
    }

    #[test]
    fn extract_color_tags_deduplicates_and_skips_invalid_values() {
        let text = "<color=#FF0000>A</color><color=bad>B</color><color=#FF0000>C</color><color=#00FF00>D</color>";
        assert_eq!(extract_color_tags(text), vec!["#FF0000", "#00FF00"]);
    }

    #[test]
    fn detects_missing_and_extra_placeholders_including_counts_and_precision_floats() {
        let base = "Speed: %.2f m/s ({unit}) %d/%d 100%%";
        let edited = "速度: %.1f m/s (%d) {extra}";
        let issues = validate_loc_entry(base, edited);

        assert!(issues.iter().any(|i| matches!(
            &i.kind,
            LocValidationKind::MissingPlaceholder { token, expected: 1, actual: 0 } if token == "%.2f"
        )));
        assert!(issues.iter().any(|i| matches!(
            &i.kind,
            LocValidationKind::MissingPlaceholder { token, expected: 1, actual: 0 } if token == "{unit}"
        )));
        assert!(issues.iter().any(|i| matches!(
            &i.kind,
            LocValidationKind::MissingPlaceholder { token, expected: 2, actual: 1 } if token == "%d"
        )));
        assert!(issues.iter().any(|i| matches!(
            &i.kind,
            LocValidationKind::ExtraPlaceholder { token, expected: 0, actual: 1 } if token == "%.1f"
        )));
        assert!(issues.iter().any(|i| matches!(
            &i.kind,
            LocValidationKind::ExtraPlaceholder { token, expected: 0, actual: 1 } if token == "{extra}"
        )));
    }
}
