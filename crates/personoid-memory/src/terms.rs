//! Tokenisation and term frequencies for the BM25 index.
//!
//! Kept deliberately small: lower-case Unicode alphanumeric words, a compact
//! English stop word list, no stemming. Deterministic across releases.

use std::collections::BTreeMap;

const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "been", "but", "by", "can", "could", "did", "do",
    "does", "for", "from", "had", "has", "have", "he", "her", "him", "his", "how", "i", "if", "in",
    "into", "is", "it", "its", "just", "me", "my", "no", "not", "of", "on", "or", "our", "out",
    "she", "so", "that", "the", "their", "them", "then", "there", "they", "this", "to", "up", "us",
    "was", "we", "were", "what", "when", "where", "which", "who", "why", "will", "with", "would",
    "you", "your", "yes", "yeah", "ok", "okay", "like", "really", "think", "very", "too", "also",
    "about", "all", "any", "some", "more", "most", "much", "many",
];

/// Split text into lower-case alphanumeric tokens, dropping stop words and
/// one-character tokens.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let flush = |current: &mut String, tokens: &mut Vec<String>| {
        if current.is_empty() {
            return;
        }
        let token = std::mem::take(current);
        if token.chars().count() >= 2 && !STOPWORDS.contains(&token.as_str()) {
            tokens.push(token);
        }
    };
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else {
            flush(&mut current, &mut tokens);
        }
    }
    flush(&mut current, &mut tokens);
    tokens
}

/// Term frequencies of a token list.
pub fn term_frequencies(tokens: &[String]) -> BTreeMap<String, u32> {
    let mut freq = BTreeMap::new();
    for token in tokens {
        *freq.entry(token.clone()).or_insert(0) += 1;
    }
    freq
}

/// Unique query terms, in order of appearance.
pub fn query_terms(text: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for token in tokenize(text) {
        if !terms.contains(&token) {
            terms.push(token);
        }
    }
    terms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_unicode_and_drops_stopwords() {
        let tokens = tokenize("The café was amazing, honestly!");
        assert!(tokens.contains(&"café".to_string()));
        assert!(tokens.contains(&"amazing".to_string()));
        assert!(tokens.contains(&"honestly".to_string()));
        assert!(!tokens.contains(&"the".to_string()));
    }

    #[test]
    fn is_case_insensitive() {
        let tokens = tokenize("The Quick brown fox and the dog");
        assert_eq!(tokens, vec!["quick", "brown", "fox", "dog"]);
    }

    #[test]
    fn counts_term_frequencies() {
        let tokens = tokenize("cat dog cat cat");
        let tf = term_frequencies(&tokens);
        assert_eq!(tf.get("cat"), Some(&3));
        assert_eq!(tf.get("dog"), Some(&1));
    }

    #[test]
    fn query_terms_are_unique() {
        let q = query_terms("cat dog cat");
        assert_eq!(q, vec!["cat", "dog"]);
    }
}
