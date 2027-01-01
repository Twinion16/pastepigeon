//! On-device, best-effort sensitive content detection.
//!
//! This is a deliberately conservative heuristic layer, not a guarantee.
//! It runs locally on both the sending and receiving device. Users remain in
//! control through sync policies and can always send an item manually.

/// Result of scanning a clipboard text item locally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SensitivityReport {
    pub flagged: bool,
    pub reasons: Vec<&'static str>,
}

impl SensitivityReport {
    fn empty() -> Self {
        Self {
            flagged: false,
            reasons: Vec::new(),
        }
    }

    fn flag(&mut self, reason: &'static str) {
        if !self.reasons.contains(&reason) {
            self.reasons.push(reason);
        }
        self.flagged = true;
    }
}

/// Scan `text` for patterns commonly found in passwords, OTPs, keys and tokens.
pub fn assess_sensitivity(text: &str) -> SensitivityReport {
    let mut report = SensitivityReport::empty();

    if has_private_key(text) {
        report.flag("private_key");
    }
    if has_jwt(text) {
        report.flag("jwt");
    }
    if has_known_token_prefix(text) {
        report.flag("api_token");
    }
    if has_secret_assignment(text) {
        report.flag("secret_assignment");
    }
    if has_otp_context(text) {
        report.flag("one_time_code");
    }
    if has_payment_card(text) {
        report.flag("payment_card");
    }

    report
}

fn has_private_key(text: &str) -> bool {
    text.contains("PRIVATE KEY-----") || text.contains("PGP PRIVATE KEY BLOCK")
}

fn has_jwt(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>')
        .any(|token| {
            let parts: Vec<&str> = token.split('.').collect();
            parts.len() == 3
                && parts[0].starts_with("eyJ")
                && parts[1].starts_with("eyJ")
                && parts[0].len() > 8
                && parts[1].len() > 8
                && parts[2].len() >= 10
        })
}

fn has_known_token_prefix(text: &str) -> bool {
    for token in
        text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '=' || c == ':')
    {
        let t = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
        if t.len() < 16 {
            continue;
        }
        if (t.starts_with("sk-") || t.starts_with("sk-proj-")) && t.len() >= 24 {
            return true;
        }
        if t.starts_with("ghp_")
            || t.starts_with("gho_")
            || t.starts_with("ghs_")
            || t.starts_with("github_pat_")
            || t.starts_with("xoxb-")
            || t.starts_with("xoxp-")
            || t.starts_with("glpat-")
        {
            return true;
        }
        if t.starts_with("AKIA")
            && t.len() == 20
            && t[4..]
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return true;
        }
        if t.starts_with("AIza") && t.len() >= 35 {
            return true;
        }
    }
    false
}

fn has_secret_assignment(text: &str) -> bool {
    // (keyword, minimum value length)
    const KEYWORDS: &[(&str, usize)] = &[
        ("password", 1),
        ("passwd", 1),
        ("passphrase", 1),
        ("pwd", 1),
        ("api_key", 6),
        ("api-key", 6),
        ("apikey", 6),
        ("client_secret", 6),
        ("access_token", 8),
        ("auth_token", 8),
        ("secret_key", 6),
        ("secret", 6),
        ("token", 8),
    ];

    for raw_line in text.lines().take(200) {
        let line = raw_line.trim();
        if line.is_empty() || line.len() > 4096 {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        for (keyword, min_len) in KEYWORDS {
            let mut search_from = 0;
            while let Some(pos) = lower[search_from..].find(keyword) {
                let start = search_from + pos;
                let end = start + keyword.len();
                // Require a word boundary before the keyword.
                let boundary_ok =
                    start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric();
                let after = &lower[end..];
                let after_trimmed = after.trim_start_matches([' ', '\t']);
                let starts_with_operator = after_trimmed.starts_with('=')
                    || after_trimmed.starts_with(':')
                    || after_trimmed.starts_with(":=");
                if boundary_ok && starts_with_operator {
                    let rest = after_trimmed[1..].trim_start_matches([' ', '\t', '"', '\'']);
                    // Value ends at whitespace, quote or common separators.
                    let value: String = rest
                        .chars()
                        .take_while(|c| {
                            !c.is_whitespace() && *c != '"' && *c != '\'' && *c != ',' && *c != ';'
                        })
                        .collect();
                    if value.len() >= *min_len {
                        return true;
                    }
                }
                search_from = end;
            }
        }
    }
    false
}

fn has_otp_context(text: &str) -> bool {
    if text.len() > 4096 {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    const CUES: &[&str] = &[
        "otp",
        "verification code",
        "one-time code",
        "one time code",
        "2fa code",
        "security code",
        "auth code",
        "login code",
        "passcode",
    ];
    if !CUES.iter().any(|cue| lower.contains(cue)) {
        return false;
    }
    // Look for a standalone 4-8 digit run.
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let len = i - start;
            let standalone = (start == 0 || !bytes[start - 1].is_ascii_alphanumeric())
                && (i == bytes.len() || !bytes[i].is_ascii_alphanumeric());
            if (4..=8).contains(&len) && standalone {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

fn has_payment_card(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut digits = String::new();
            while i < bytes.len()
                && (bytes[i].is_ascii_digit() || bytes[i] == b' ' || bytes[i] == b'-')
            {
                if bytes[i].is_ascii_digit() {
                    digits.push(bytes[i] as char);
                }
                i += 1;
            }
            // Ignore trailing separators.
            let mut end = i;
            while end > start && !bytes[end - 1].is_ascii_digit() {
                end -= 1;
            }
            let standalone = (start == 0 || !bytes[start - 1].is_ascii_alphanumeric())
                && (end == bytes.len() || !bytes[end].is_ascii_alphanumeric());
            if standalone
                && (13..=19).contains(&digits.len())
                && luhn_valid(&digits)
                && digits
                    .chars()
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    > 1
            {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

fn luhn_valid(digits: &str) -> bool {
    let mut sum = 0u32;
    let mut double = false;
    for ch in digits.chars().rev() {
        let Some(d) = ch.to_digit(10) else {
            return false;
        };
        let mut v = d;
        if double {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        double = !double;
    }
    sum % 10 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_content_is_not_flagged() {
        for text in [
            "hello world",
            "https://example.com/docs/getting-started",
            "The quick brown fox jumps over the lazy dog.",
            "Meeting notes:\n- discuss roadmap\n- ship the alpha",
            "fn main() {\n    println!(\"hi\");\n}",
            "Order number 1234567890123456", // fails Luhn and is not adjacent to cues
            "Your order 1234 has shipped",
        ] {
            let r = assess_sensitivity(text);
            assert!(!r.flagged, "unexpectedly flagged {text:?}: {r:?}");
        }
    }

    #[test]
    fn password_assignments_are_flagged() {
        for text in [
            "password = hunter2",
            "pwd: s3cret",
            "My passwd = x",
            "passwd: abc",
        ] {
            let r = assess_sensitivity(text);
            assert!(r.flagged, "expected flag for {text:?}");
        }
        assert_eq!(
            assess_sensitivity("passwd: abc").reasons,
            vec!["secret_assignment"]
        );
    }

    #[test]
    fn otp_with_context_is_flagged() {
        assert!(assess_sensitivity("Your verification code is 482913").flagged);
        assert!(assess_sensitivity("OTP: 1234").flagged);
        assert!(!assess_sensitivity("There were 482913 birds").flagged);
    }

    #[test]
    fn keys_tokens_and_jwts_are_flagged() {
        assert!(assess_sensitivity("-----BEGIN OPENSSH PRIVATE KEY-----\nabc").flagged);
        assert!(assess_sensitivity("ghp_abcdefghijklmnopqrstuvwxyz0123456789").flagged);
        assert!(assess_sensitivity("AKIAIOSFODNN7EXAMPLE").flagged);
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        assert!(assess_sensitivity(jwt).flagged);
        assert!(assess_sensitivity("api_key = abcd1234efgh").flagged);
        assert!(!assess_sensitivity("api_key = abc").flagged);
    }

    #[test]
    fn luhn_cards_are_flagged() {
        let r = assess_sensitivity("4111 1111 1111 1111");
        assert!(r.flagged);
        assert_eq!(r.reasons, vec!["payment_card"]);
        assert!(!luhn_valid("4111111111111112"));
    }
}
