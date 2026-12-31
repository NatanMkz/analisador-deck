//! Interface de linha de comando do analisador de decks.
//!
//! Esta camada so orquestra: le argumentos, pede dados a `ygo-data`, chama
//! `ygo-core` e formata. Nenhuma regra de dominio mora aqui.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ygo_core::analysis::{DeckAnalysis, analyze};
use ygo_core::card::CardId;
use ygo_core::db::CardDb;
use ygo_core::deck::Deck;
use ygo_core::diff::{self, Severity, ValidationReport};
use ygo_core::simulation::sample_hand;
use ygo_core::{hypergeom, ydk};

#[derive(Parser)]
#[command(
    name = "ygo",
    about = "Analisador de decks de Yu-Gi-Oh!",
    long_about = "Analisa composicao, consistencia e probabilidade de abertura de um deck.",
    version
)]
struct Cli {
    /// Onde guardar o cache de cartas.
    #[arg(long, global = true, default_value = ".cache")]
    cache: PathBuf,

    /// Nunca acessar a rede; usar apenas o que ja esta em cache.
    #[arg(long, global = true)]
    offline: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Analisa um deck completo.
    Analyze {
        /// Caminho do arquivo .ydk.
        deck: PathBuf,
        /// Quantas maos simular.
        #[arg(long, default_value_t = 100_000)]
        iterations: usize,
        /// Emitir JSON em vez de texto.
        #[arg(long)]
        json: bool,
    },
    /// Sorteia uma mao inicial.
    Hand {
        deck: PathBuf,
        /// Tamanho da mao: 5 jogando primeiro, 6 por segundo.
        #[arg(long, default_value_t = 5)]
        size: usize,
        /// Semente, para reproduzir a mesma mao.
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Confere a legalidade do deck e lista todos os problemas de uma vez.
    Validate { deck: PathBuf },
    /// Compara dois decks e mostra o que mudou.
    Diff { antes: PathBuf, depois: PathBuf },
    /// Calcula a hipergeometrica direto, sem precisar de deck.
    Odds {
        /// Tamanho do deck.
        #[arg(long, default_value_t = 40)]
        population: usize,
        /// Quantas copias da carta.
        #[arg(long)]
        copies: usize,
        /// Quantas cartas compradas.
        #[arg(long, default_value_t = 5)]
        draws: usize,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("erro: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Command::Odds {
            population,
            copies,
            draws,
        } => {
            let d = hypergeom::Draw::new(population, copies, draws)?;
            println!("Deck de {population} cartas, {copies} copias, comprando {draws}:\n");
            println!("  pelo menos 1 ....... {}", pct(d.at_least(1)));
            println!("  pelo menos 2 ....... {}", pct(d.at_least(2)));
            println!("  exatamente 0 ....... {}", pct(d.exactly(0)));
            println!("  copias esperadas ... {:.2}", d.expected());
            Ok(())
        }

        Command::Validate { deck } => {
            let (parsed, db, _) = carregar(&deck, &cli.cache, cli.offline)?;
            let relatorio = diff::validate(&parsed, &db);
            imprimir_validacao(&relatorio);
            // Deck ilegal faz o comando sair com erro, para dar em script.
            if relatorio.legal {
                Ok(())
            } else {
                Err("deck ilegal".into())
            }
        }

        Command::Diff { antes, depois } => {
            let (a, db_a, _) = carregar(&antes, &cli.cache, cli.offline)?;
            let (b, _, _) = carregar(&depois, &cli.cache, cli.offline)?;
            let d = diff::diff_with_db(&a, &b, &db_a);

            println!("\n{} -> {}\n", antes.display(), depois.display());
            for zona in d.zones() {
                if zona.is_empty() {
                    continue;
                }
                titulo(zona.zone.label());
                for mudanca in zona.changes() {
                    println!("  {mudanca}");
                }
            }
            if d.is_empty() {
                println!("  Os dois decks sao identicos.");
            }
            println!();
            Ok(())
        }

        Command::Hand { deck, size, seed } => {
            let (parsed, db, _) = carregar(&deck, &cli.cache, cli.offline)?;
            let mao = sample_hand(&parsed.main, size, seed);
            println!("Mao de {} cartas (semente {seed}):\n", mao.len());
            for id in mao {
                println!("  {}", nome(&db, id));
            }
            Ok(())
        }

        Command::Analyze {
            deck,
            iterations,
            json,
        } => {
            let (parsed, db, baixadas) = carregar(&deck, &cli.cache, cli.offline)?;
            if baixadas > 0 {
                eprintln!("({baixadas} cartas baixadas e guardadas em cache)\n");
            }

            let analise = analyze(&parsed, &db, iterations)?;
            let validacao = diff::validate(&parsed, &db);

            if json {
                println!("{}", serde_json::to_string_pretty(&analise)?);
            } else {
                imprimir(&analise, &db, &deck, &validacao);
            }
            Ok(())
        }
    }
}

/// Le o `.ydk`, resolve as cartas e devolve tudo junto.
fn carregar(
    caminho: &Path,
    cache: &Path,
    offline: bool,
) -> Result<(Deck, CardDb, usize), Box<dyn std::error::Error>> {
    let texto = std::fs::read_to_string(caminho)
        .map_err(|e| format!("nao consegui ler {}: {e}", caminho.display()))?;
    let deck = ydk::parse(&texto)?;

    let todos: Vec<CardId> = deck
        .main
        .iter()
        .chain(&deck.extra)
        .chain(&deck.side)
        .copied()
        .collect();

    let client = ygo_data::Client::new(cache).offline(offline);
    let (db, baixadas) = client.ensure_cards(&todos)?;
    Ok((deck, db, baixadas))
}

fn nome(db: &CardDb, id: CardId) -> String {
    db.get(id)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| format!("<desconhecida {id}>"))
}

fn pct(p: f64) -> String {
    format!("{:>6.2}%", p * 100.0)
}

fn titulo(t: &str) {
    println!("\n{t}");
    println!("{}", "-".repeat(t.len()));
}

fn imprimir_validacao(r: &ValidationReport) {
    if r.is_clean() {
        return;
    }
    titulo("Legalidade");
    for f in &r.findings {
        let marca = match f.severity {
            Severity::Error => "ERRO ",
            Severity::Warning => "aviso",
        };
        println!("  [{marca}] {}", f.message);
    }
    if r.legal {
        println!("\n  O deck e legal, mas tem {} aviso(s).", r.warning_count);
    } else {
        println!("\n  O deck e ILEGAL: {} erro(s).", r.error_count);
    }
}

fn imprimir(a: &DeckAnalysis, db: &CardDb, caminho: &Path, val: &ValidationReport) {
    let c = &a.composition;

    println!("\n=== {} ===", caminho.display());

    titulo("Composicao");
    println!(
        "  main {} | extra {} | side {}",
        c.main_size, c.extra_size, c.side_size
    );
    println!(
        "  monstros {} | magicas {} | armadilhas {}",
        c.monsters, c.spells, c.traps
    );

    let proporcoes: Vec<String> = c
        .copy_spread
        .iter()
        .rev()
        .map(|(copias, qtd)| format!("{qtd} carta(s) em {copias}x"))
        .collect();
    if !proporcoes.is_empty() {
        println!("  proporcoes: {}", proporcoes.join(", "));
    }

    titulo("Papeis no main deck");
    for (papel, qtd) in &c.by_role {
        println!("  {papel:<14} {qtd:>3}");
    }

    if !c.level_curve.is_empty() {
        titulo("Curva de niveis");
        for (nivel, qtd) in &c.level_curve {
            println!("  nivel {nivel:<2} {:<3} {}", qtd, "#".repeat(*qtd));
        }
    }

    // A legalidade vem antes dos numeros: nao adianta analisar consistencia
    // de um deck que nao pode ser registrado.
    imprimir_validacao(val);

    titulo("Chance de abrir (jogando 1o / 2o)");
    for o in &a.opening {
        println!(
            "  {:<14} {:>2}x   {} / {}",
            o.role,
            o.copies,
            pct(o.going_first),
            pct(o.going_second)
        );
    }

    // Um deck sem starter nao e analisavel: vale gritar, nao sussurrar.
    if let Some(s) = a.opening.iter().find(|o| o.role == "starter") {
        titulo("Leitura");
        if s.copies == 0 {
            println!("  Nenhum starter reconhecido. A heuristica pode ter falhado,");
            println!("  ou o deck realmente nao tem como iniciar combo.");
        } else if s.going_first < 0.70 {
            println!(
                "  So {} das maos abrem com starter jogando primeiro.",
                pct(s.going_first).trim()
            );
            println!("  Decks consistentes costumam ficar acima de 70%.");
        } else {
            println!(
                "  {} das maos abrem com starter jogando primeiro.",
                pct(s.going_first).trim()
            );
        }
    }

    if let Some(g) = a.opening.iter().find(|o| o.role == "garnet")
        && g.copies > 0
    {
        println!(
            "  {} das maos trazem ao menos um garnet (carta morta).",
            pct(g.going_first).trim()
        );
    }

    if !a.unknown_cards.is_empty() {
        titulo("Cartas nao encontradas");
        println!("  {} passcode(s) fora da base:", a.unknown_cards.len());
        for id in a.unknown_cards.iter().take(10) {
            println!("    {id}");
        }
        println!("  (rode sem --offline para baixa-las)");
    }

    // O rodape existe para o usuario poder auditar a heuristica, que erra.
    let incertas: Vec<_> = a
        .classifications
        .iter()
        .filter(|(_, c)| c.confidence < 0.6)
        .collect();
    if !incertas.is_empty() {
        titulo("Classificacoes de baixa confianca");
        for (id, c) in incertas.iter().take(8) {
            println!("  {:<40} {}", nome(db, **id), c.role.label());
        }
        println!("  (a classificacao e heuristica; confira estas)");
    }

    println!();
}
