//! Regressao da heuristica de papel, a partir das correcoes ja feitas a mao.
//!
//! O arquivo e lido com `include_str!`, em tempo de compilacao: `ygo-core`
//! nao faz I/O, e o teste nao deveria ser o unico lugar onde faz. De quebra,
//! o conjunto entra no binario de teste e a suite nao depende do diretorio
//! de trabalho de quem roda.

use ygo_core::casos::{self, CASOS_VERSION, Casos};

const BRUTO: &str = include_str!("../../../casos/papeis.json");

fn carregar() -> Casos {
    serde_json::from_str(BRUTO).expect("casos/papeis.json nao e um arquivo de casos valido")
}

#[test]
fn versao_do_arquivo_e_a_que_este_codigo_le() {
    assert_eq!(
        carregar().version,
        CASOS_VERSION,
        "o arquivo de casos esta noutra versao; regenere com `ygo casos`"
    );
}

/// O teste central: a heuristica pode estar errada, mas nao pode MUDAR sem
/// que alguem perceba.
#[test]
fn a_heuristica_responde_o_que_esta_gravado() {
    let casos = carregar();
    let r = casos::avaliar(&casos);

    if r.estavel() {
        return;
    }

    let mut msg = format!(
        "a heuristica mudou de resposta em {} de {} caso(s):\n",
        r.divergencias.len(),
        r.total
    );
    for d in &r.divergencias {
        msg.push_str(&format!(
            "\n  {} (#{})\n    {}: gravado {}, agora {}; voce disse {}",
            d.card_name,
            d.card_id,
            d.mudanca.label(),
            d.gravado.label(),
            d.agora.label(),
            d.expected.label(),
        ));
    }
    msg.push_str(
        "\n\nSe a mudanca era intencional, rode `cargo run -p ygo-cli -- casos \
         --papeis-de <arquivo>` para gravar o novo estado como referencia.",
    );
    // `Corrigiu` tambem reprova, e de proposito: uma melhora que nao e
    // registrada some, e na proxima regressao ninguem sabe que existia.
    panic!("{msg}");
}

/// Cada caso tem de ser um julgamento de verdade, nao uma linha vazia.
#[test]
fn casos_sao_coerentes() {
    let casos = carregar();
    let mut vistos = std::collections::BTreeSet::new();
    for c in &casos.casos {
        assert!(
            vistos.insert(c.card.id),
            "carta #{} aparece duas vezes",
            c.card.id
        );
        assert!(!c.card.name.is_empty(), "carta #{} sem nome", c.card.id);
        // Sem o texto a heuristica nao tem o que ler, e o caso mediria nada.
        assert!(
            !c.card.desc.is_empty(),
            "{} esta sem texto; o caso nao testaria a heuristica",
            c.card.name
        );
    }
}

/// Relatorio legivel, para `cargo test -- --nocapture` dizer onde estamos.
#[test]
fn resumo() {
    let casos = carregar();
    let r = casos::avaliar(&casos);
    println!(
        "casos de papel: {} no total, {} em que a heuristica concorda ({:.0}%)",
        r.total,
        r.acertos,
        r.acuracia() * 100.0
    );
    for c in &casos.casos {
        let atual = ygo_core::classify::classify(&c.card).role;
        let marca = if atual == c.expected { "ok " } else { "err" };
        println!(
            "  [{marca}] {} — voce: {}, heuristica: {}{}",
            c.card.name,
            c.expected.label(),
            atual.label(),
            c.note
                .as_deref()
                .map(|n| format!("  ({n})"))
                .unwrap_or_default()
        );
    }
}
