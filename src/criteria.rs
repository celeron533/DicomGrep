use dicom_core::Tag;
use regex::{Regex, RegexBuilder};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MatchPattern {
    #[default]
    Normal,
    Wildcard,
    Regex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateTag {
    pub group: u16,
    pub offset: u8,
    pub creator: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagSelector {
    Numeric(Tag),
    Private(PrivateTag),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagCondition {
    pub selector: TagSelector,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagExpression {
    Condition(TagCondition),
    And(Vec<TagExpression>),
    Or(Vec<TagExpression>),
}

impl PrivateTag {
    pub fn parse(tag: &str, creator: &str) -> Result<Self, String> {
        let tag = tag.trim();
        let tag = tag
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(tag);
        let (group, element) = if let Some(parts) = tag.split_once(',') {
            parts
        } else if tag.len() == 8 && tag.is_ascii() {
            tag.split_at(4)
        } else {
            return Err("Private Tag must use (GGGG,xxEE)".into());
        };
        if group.len() != 4
            || element.len() != 4
            || !group.is_ascii()
            || !element.is_ascii()
            || !element[..2].eq_ignore_ascii_case("xx")
        {
            return Err("Private Tag must use (GGGG,xxEE)".into());
        }
        let group = u16::from_str_radix(group, 16).map_err(|_| "Invalid private group")?;
        let offset = u8::from_str_radix(&element[2..], 16).map_err(|_| "Invalid private offset")?;
        let creator = creator.trim_end_matches([' ', '\0']);
        if group % 2 == 0 || creator.is_empty() {
            return Err("Private Tag requires an odd group and a nonempty creator".into());
        }
        Ok(Self {
            group,
            offset,
            creator: creator.to_owned(),
        })
    }

    pub fn tag_string(&self) -> String {
        format!("({:04X},xx{:02X})", self.group, self.offset)
    }
}

#[derive(Debug, Clone)]
pub struct SearchCriteria {
    pub search_path: PathBuf,
    pub file_types: String,
    pub search_sop_class_uid: String,
    pub search_tag: Option<Tag>,
    pub private_tag: Option<PrivateTag>,
    pub search_text: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub include_subfolders: bool,
    pub match_pattern: MatchPattern,
    pub search_in_results: bool,
    pub search_threads: usize,
}

impl Default for SearchCriteria {
    fn default() -> Self {
        Self {
            search_path: PathBuf::from("."),
            file_types: "*.dcm".into(),
            search_sop_class_uid: String::new(),
            search_tag: None,
            private_tag: None,
            search_text: String::new(),
            case_sensitive: false,
            whole_word: false,
            include_subfolders: false,
            match_pattern: MatchPattern::Normal,
            search_in_results: false,
            search_threads: 0,
        }
    }
}

impl SearchCriteria {
    /// Validate the search value using the same options as a search.
    pub fn validate_search_text(&self) -> Result<(), regex::Error> {
        ValueMatcher::new(self).map(|_| ())
    }
}

pub(crate) struct ValueMatcher(Option<Regex>);

impl ValueMatcher {
    pub(crate) fn new(criteria: &SearchCriteria) -> Result<Self, regex::Error> {
        Self::with_text(criteria, &criteria.search_text)
    }

    pub(crate) fn with_text(
        criteria: &SearchCriteria,
        search_text: &str,
    ) -> Result<Self, regex::Error> {
        if search_text.trim().is_empty() {
            return Ok(Self(None));
        }
        let mut pattern = match criteria.match_pattern {
            MatchPattern::Normal => regex::escape(search_text),
            MatchPattern::Wildcard => regex::escape(search_text)
                .replace(r"\*", ".*")
                .replace(r"\?", ".{1}"),
            MatchPattern::Regex => search_text.to_owned(),
        };
        if criteria.whole_word {
            if !pattern.starts_with('^') {
                pattern.insert(0, '^');
            }
            if !pattern.ends_with('$') {
                pattern.push('$');
            }
        }
        RegexBuilder::new(&pattern)
            .case_insensitive(!criteria.case_sensitive)
            .dot_matches_new_line(true)
            .build()
            .map(|regex| Self(Some(regex)))
    }

    pub(crate) fn matches(&self, values: &[String]) -> bool {
        self.0.as_ref().is_none_or(|regex| {
            values
                .iter()
                .any(|value| !value.is_empty() && regex.is_match(value))
        })
    }

    pub(crate) fn matches_str(&self, value: &str) -> bool {
        self.0
            .as_ref()
            .is_none_or(|regex| !value.is_empty() && regex.is_match(value))
    }

    pub(crate) fn matches_components(&self, value: &str) -> bool {
        self.0.as_ref().is_none_or(|regex| {
            value
                .split('\\')
                .any(|component| !component.is_empty() && regex.is_match(component))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_tags_accept_optional_comma() {
        let expected = PrivateTag::parse("(0011,xx01)", "ACME").unwrap();
        for text in ["0011,xx01", "0011xx01", "(0011XX01)"] {
            assert_eq!(PrivateTag::parse(text, "ACME").unwrap(), expected, "{text}");
        }
        for text in [
            "001xx01",
            "(0011xx01",
            "0011,xx01)",
            "0011,,xx01",
            "0011xx0z",
        ] {
            assert!(PrivateTag::parse(text, "ACME").is_err(), "{text}");
        }
    }

    #[test]
    fn matching_modes_follow_csharp_semantics() {
        for (text, mode, whole, sensitive, value, expected) in [
            (
                "smith",
                MatchPattern::Normal,
                false,
                false,
                "Smith^John",
                true,
            ),
            (
                "smith",
                MatchPattern::Normal,
                false,
                true,
                "Smith^John",
                false,
            ),
            (
                "smith",
                MatchPattern::Normal,
                true,
                false,
                "Smith^John",
                false,
            ),
            ("a.b", MatchPattern::Normal, false, false, "a-b", false),
            (
                "Sm?th*",
                MatchPattern::Wildcard,
                true,
                false,
                "Smith^John",
                true,
            ),
            ("a*b", MatchPattern::Wildcard, true, false, "a\nb", true),
            (r"^\d{3}$", MatchPattern::Regex, false, false, "123", true),
            (" ", MatchPattern::Normal, false, false, "", true),
        ] {
            let criteria = SearchCriteria {
                search_text: text.into(),
                match_pattern: mode,
                whole_word: whole,
                case_sensitive: sensitive,
                ..Default::default()
            };
            assert_eq!(
                ValueMatcher::new(&criteria)
                    .unwrap()
                    .matches(&[value.into()]),
                expected,
                "{text:?}"
            );
        }
    }

    #[test]
    fn matches_any_individual_value() {
        let criteria = SearchCriteria {
            search_text: "PRIMARY".into(),
            whole_word: true,
            ..Default::default()
        };
        assert!(
            ValueMatcher::new(&criteria)
                .unwrap()
                .matches(&["ORIGINAL".into(), "PRIMARY".into()])
        );
    }

    #[test]
    fn matches_direct_strings_and_components_without_value_vectors() {
        let criteria = SearchCriteria {
            search_text: "PRIMARY".into(),
            whole_word: true,
            ..Default::default()
        };
        let matcher = ValueMatcher::new(&criteria).unwrap();
        assert!(matcher.matches_str("PRIMARY"));
        assert!(!matcher.matches_str("PRIMARY\\SECONDARY"));
        assert!(matcher.matches_components("ORIGINAL\\PRIMARY"));
        assert!(!matcher.matches_components("SECONDARY"));
    }

    #[test]
    fn invalid_regex_is_rejected() {
        let criteria = SearchCriteria {
            search_text: "[".into(),
            match_pattern: MatchPattern::Regex,
            ..Default::default()
        };
        assert!(ValueMatcher::new(&criteria).is_err());
    }

    #[test]
    fn search_text_validation_uses_search_matching_rules() {
        for (text, whole_word, case_sensitive, valid) in [
            ("", false, false, true),
            ("  ", true, true, true),
            (r"^\p{Greek}+$", true, false, true),
            (r"(?=a)", false, false, false),
            ("[", true, true, false),
        ] {
            let criteria = SearchCriteria {
                search_text: text.into(),
                match_pattern: MatchPattern::Regex,
                whole_word,
                case_sensitive,
                ..Default::default()
            };
            assert_eq!(criteria.validate_search_text().is_ok(), valid, "{text:?}");
            assert_eq!(
                criteria.validate_search_text().is_ok(),
                ValueMatcher::new(&criteria).is_ok(),
                "{text:?}"
            );
        }
    }
}
