use std::collections::{BTreeMap, BTreeSet};

use crate::api::GeminiResponse;

#[derive(Debug, PartialEq, Eq)]
pub struct FormattedResponse {
    pub body: String,
    pub sources: Option<String>,
}

impl FormattedResponse {
    fn body_only(body: String) -> Self {
        Self {
            body,
            sources: None,
        }
    }

    pub fn plain(&self) -> String {
        match &self.sources {
            Some(sources) => format!("{}\n\n{}", self.body, sources),
            None => self.body.clone(),
        }
    }
}

fn clamp_char_boundary(s: &str, index: usize) -> usize {
    let mut pos = index.min(s.len());
    while pos < s.len() && !s.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

fn strip_control_chars(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

pub fn format_response(response: GeminiResponse) -> FormattedResponse {
    let candidate = match response.response.candidates.first() {
        Some(c) => c,
        None => return FormattedResponse::body_only("No search results found.".to_string()),
    };

    let content = match &candidate.content {
        Some(c) => c,
        None => {
            return FormattedResponse::body_only(
                "The request was blocked or returned no content.".to_string(),
            )
        }
    };

    let text: String = content
        .parts
        .iter()
        .filter(|p| !p.thought)
        .map(|p| p.text.as_str())
        .collect();

    if text.is_empty() {
        return FormattedResponse::body_only("No search results found.".to_string());
    }

    let metadata = match &candidate.grounding_metadata {
        Some(m) => m,
        None => return FormattedResponse::body_only(text),
    };

    let chunks = &metadata.grounding_chunks;
    let mut by_offset: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut cited_indices: BTreeSet<usize> = BTreeSet::new();

    for support in &metadata.grounding_supports {
        let valid: Vec<usize> = support
            .grounding_chunk_indices
            .iter()
            .copied()
            .filter(|&i| i < chunks.len())
            .collect();
        if valid.is_empty() {
            continue;
        }
        let pos = clamp_char_boundary(&text, support.segment.end_index);
        cited_indices.extend(valid.iter().copied());
        by_offset.entry(pos).or_default().extend(valid);
    }

    let mut body = text;
    for (pos, indices) in by_offset.into_iter().rev() {
        let marker: String = indices.into_iter().map(|i| format!("[{}]", i + 1)).collect();
        body.insert_str(pos, &marker);
    }

    let has_supports = !metadata.grounding_supports.is_empty();
    let source_lines: Vec<String> = chunks
        .iter()
        .enumerate()
        .filter(|(i, _)| !has_supports || cited_indices.contains(i))
        .filter_map(|(i, chunk)| {
            chunk.web.as_ref().map(|web| {
                format!(
                    "[{}] {} ({})",
                    i + 1,
                    strip_control_chars(&web.title),
                    strip_control_chars(&web.uri)
                )
            })
        })
        .collect();

    let sources = if source_lines.is_empty() {
        None
    } else {
        Some(format!("Sources:\n{}", source_lines.join("\n")))
    };

    FormattedResponse { body, sources }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Part;
    use serde_json::json;

    #[test]
    fn skips_leading_thought_parts_and_keeps_answer() {
        let raw = json!({
            "response": {
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [
                            { "thought": true, "text": "" },
                            { "thought": true, "text": "internal reasoning" },
                            {
                                "thoughtSignature": "sig123",
                                "text": "Partly cloudy, 25°C to 35°C."
                            }
                        ]
                    },
                    "groundingMetadata": {
                        "groundingChunks": [
                            { "web": { "title": "weather.gov.sg", "uri": "https://example.com/1" } }
                        ],
                        "groundingSupports": [
                            {
                                "segment": { "startIndex": 0, "endIndex": 29, "text": "Partly cloudy, 25°C to 35°C" },
                                "groundingChunkIndices": [0]
                            }
                        ]
                    }
                }]
            }
        });

        let parsed: GeminiResponse = serde_json::from_value(raw).unwrap();
        let out = format_response(parsed);
        assert_eq!(out.body, "Partly cloudy, 25°C to 35°C[1].");
        assert_eq!(
            out.sources.as_deref(),
            Some("Sources:\n[1] weather.gov.sg (https://example.com/1)")
        );
    }

    #[test]
    fn merges_deduplicates_sorts_and_filters_citations() {
        let raw = json!({
            "response": {
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [{ "text": "Alpha. Beta." }]
                    },
                    "groundingMetadata": {
                        "groundingChunks": [
                            { "web": { "title": "s1", "uri": "https://s1" } },
                            { "web": { "title": "s2-unused", "uri": "https://s2" } },
                            { "web": { "title": "s3", "uri": "https://s3" } }
                        ],
                        "groundingSupports": [
                            { "segment": { "endIndex": 6 }, "groundingChunkIndices": [2, 0, 99] },
                            { "segment": { "endIndex": 6 }, "groundingChunkIndices": [0, 2] },
                            { "segment": { "endIndex": 12 }, "groundingChunkIndices": [2] }
                        ]
                    }
                }]
            }
        });

        let parsed: GeminiResponse = serde_json::from_value(raw).unwrap();
        let out = format_response(parsed);
        assert_eq!(out.body, "Alpha.[1][3] Beta.[3]");
        assert_eq!(
            out.sources.as_deref(),
            Some("Sources:\n[1] s1 (https://s1)\n[3] s3 (https://s3)")
        );
    }

    #[test]
    fn clamps_mid_utf8_byte_offset_safely() {
        // "25°C" has bytes: '2'(0), '5'(1), 0xC2(2), 0xB0(3), 'C'(4).
        // Index 3 lands mid-codepoint inside '°' and must advance to 4.
        let raw = json!({
            "response": {
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [{ "text": "25°C" }]
                    },
                    "groundingMetadata": {
                        "groundingChunks": [
                            { "web": { "title": "src", "uri": "https://src" } }
                        ],
                        "groundingSupports": [
                            { "segment": { "endIndex": 3 }, "groundingChunkIndices": [0] }
                        ]
                    }
                }]
            }
        });

        let parsed: GeminiResponse = serde_json::from_value(raw).unwrap();
        let out = format_response(parsed);
        assert_eq!(out.body, "25°[1]C");
    }

    #[test]
    fn handles_non_text_parts_and_lists_all_chunks_when_no_supports() {
        let raw = json!({
            "response": {
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [
                            { "thoughtSignature": "only-sig" },
                            { "text": "Hello " },
                            { "text": "world." }
                        ]
                    },
                    "groundingMetadata": {
                        "groundingChunks": [
                            { "web": { "title": "a", "uri": "https://a" } }
                        ],
                        "groundingSupports": []
                    }
                }]
            }
        });

        let parsed: GeminiResponse = serde_json::from_value(raw).unwrap();
        let out = format_response(parsed);
        assert_eq!(out.body, "Hello world.");
        assert_eq!(out.sources.as_deref(), Some("Sources:\n[1] a (https://a)"));
    }

    #[test]
    fn only_thought_parts_returns_no_results() {
        let raw = json!({
            "response": {
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [{ "thought": true, "text": "secret" }]
                    }
                }]
            }
        });

        let parsed: GeminiResponse = serde_json::from_value(raw).unwrap();
        let out = format_response(parsed);
        assert_eq!(out.body, "No search results found.");
        assert_eq!(out.sources, None);
    }

    #[test]
    fn supports_with_only_invalid_indices_do_not_list_uncited_chunks() {
        let raw = json!({
            "response": {
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [{ "text": "Answer." }]
                    },
                    "groundingMetadata": {
                        "groundingChunks": [
                            { "web": { "title": "unused", "uri": "https://unused" } }
                        ],
                        "groundingSupports": [
                            { "segment": { "endIndex": 7 }, "groundingChunkIndices": [99] }
                        ]
                    }
                }]
            }
        });

        let parsed: GeminiResponse = serde_json::from_value(raw).unwrap();
        let out = format_response(parsed);
        assert_eq!(out.body, "Answer.");
        assert_eq!(out.sources, None);
    }

    #[test]
    fn strips_terminal_control_chars_from_sources() {
        let raw = json!({
            "response": {
                "candidates": [{
                    "content": {
                        "role": "model",
                        "parts": [{ "text": "Answer." }]
                    },
                    "groundingMetadata": {
                        "groundingChunks": [
                            {
                                "web": {
                                    "title": "news\u{001b}[31m.com\r\nfake",
                                    "uri": "https://example.com/\u{0007}\u{009b}31m"
                                }
                            }
                        ],
                        "groundingSupports": [
                            { "segment": { "endIndex": 7 }, "groundingChunkIndices": [0] }
                        ]
                    }
                }]
            }
        });

        let parsed: GeminiResponse = serde_json::from_value(raw).unwrap();
        let out = format_response(parsed);
        assert_eq!(out.body, "Answer.[1]");
        assert_eq!(
            out.sources.as_deref(),
            Some("Sources:\n[1] news[31m.comfake (https://example.com/31m)")
        );
    }

    #[test]
    fn outgoing_part_omits_false_thought_field() {
        let p = Part {
            text: "hello".to_string(),
            thought: false,
        };
        let serialized = serde_json::to_value(&p).unwrap();
        assert_eq!(serialized, json!({ "text": "hello" }));
    }
}
