use novidia_backend_rust::telemetry::*;
use serde_json::json;

#[test]
fn estima_tokens_igual_ao_ts() {
    assert_eq!(estimate_tokens_str(""), 0);
    assert_eq!(estimate_tokens_str("hello"), 3);
    assert_eq!(estimate_tokens_str("hello world"), 6);
    assert_eq!(estimate_tokens_str("olá mundo"), 6);
    assert_eq!(estimate_tokens_str(&"a".repeat(100)), 36);
    assert_eq!(estimate_tokens_str(&"linha de código\n".repeat(3)), 30);
    assert_eq!(
        estimate_tokens(&json!({"role": "user", "content": "Oi"})),
        15
    );
}

#[test]
fn classifica_nomes() {
    assert_eq!(classify_name("mcp__playwright__click"), ClassifiedName { kind: ItemKind::Mcp, name: "playwright".into() });
    assert_eq!(classify_name("skill__impeccable"), ClassifiedName { kind: ItemKind::Skill, name: "impeccable".into() });
    assert_eq!(classify_name("skills-impeccable"), ClassifiedName { kind: ItemKind::Skill, name: "impeccable".into() });
    assert_eq!(classify_name("Read"), ClassifiedName { kind: ItemKind::Tool, name: "Read".into() });
    assert_eq!(classify_name("  mcp__srv__tool  "), ClassifiedName { kind: ItemKind::Mcp, name: "srv".into() });
}

#[test]
fn detecta_skills_na_ordem_dos_padroes_do_ts() {
    let names = detect_skills("<skill-loaded name=\"impeccable\">x</skill-loaded>\nSkill: foo\n# skill: bar");
    assert_eq!(names, vec!["impeccable".to_string(), "bar".to_string(), "foo".to_string()]);
}

#[test]
fn escala_categorias_para_o_medido() {
    let cats = vec![
        NamedItem { kind: NamedKind::Tool, name: "a".into(), tokens: 10 },
        NamedItem { kind: NamedKind::Tool, name: "b".into(), tokens: 30 },
    ];
    let scaled = scale_to_measured(&cats, 100, 40);
    assert_eq!(scaled[0].tokens, 25);
    assert_eq!(scaled[1].tokens, 75);
    // sem medido: devolve copia igual
    assert_eq!(scale_to_measured(&cats, 0, 40), cats);
}

#[test]
fn analisa_requisicao_como_o_ts() {
    let input = json!({
        "messages": [
            {"role": "system", "content": "<skill-loaded name=\"impeccable\">conteúdo da skill</skill-loaded>"},
            {"role": "user", "content": "resuma o repositório"},
            {"role": "tool", "tool_call_id": "call_1", "content": "conteúdo do arquivo"}
        ],
        "tools": [
            {"type": "function", "function": {"name": "mcp__playwright__click", "description": "clica"}},
            {"type": "function", "function": {"name": "Read", "description": "lê"}}
        ]
    });
    let a = analyze_request(&input);
    assert_eq!(a.declared.len(), 2);
    assert_eq!(a.declared[0].kind, NamedKind::Mcp);
    assert_eq!(a.declared[1].kind, NamedKind::Tool);
    assert_eq!(a.skills.len(), 1);
    assert_eq!(a.skills[0].name, "impeccable");
    assert!(a.prompts.iter().any(|p| p.role == "user"));
    assert_eq!(a.results[0].name, "call_1");
    assert!(a.estimated_input > 0);
}
