use serde_json::json;
use swarm_ai::anthropic::citations::CitedResponse;

#[test]
fn evidence_must_match_the_source_range_and_its_own_response_block() {
    let doc = "π Revenue: $1,200 million. Margin: 20%.";
    let end = doc.find(" Margin").unwrap();
    let cite = json!({"type":"char_location","document_index":0,"start_char_index":0,"end_char_index":doc[..end].chars().count(),"cited_text":&doc[..end]});
    let mut bad = cite.clone();
    bad["cited_text"] = json!("99%");
    let response:CitedResponse=serde_json::from_value(json!({"usage":{},"content":[{"type":"text","text":"Revenue reached $1200 million and growth was 30%.","citations":[cite]},{"type":"text","text":"Next: $1200 billion and 99%.","citations":[bad]},{"type":"text","text":"Uncited: $1200 million."}]})).unwrap();
    assert_eq!(
        response.uncited_numbers(doc),
        ["30%", "$1200billion", "99%", "$1200million"]
    );
}
