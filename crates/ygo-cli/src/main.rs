//! Interface de linha de comando do analisador de decks.
//!
//! Esta camada so orquestra: le argumentos, pede dados a `ygo-data`, chama
//! `ygo-core` e formata. Nenhuma regra de dominio mora aqui.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ygo_core::analysis::{self, DeckAnalysis};
use ygo_core::card::CardId;
use ygo_core::casos::{self, Caso, Casos, Mudanca};
use ygo_core::condition::Condition;
use ygo_core::cooccurrence::{self, Corpus, SynergyConfig, SynergyReport, SynergyTable, Veredito};
use ygo_core::db::CardDb;
use ygo_core::diff::{self, Severity, ValidationReport};
use ygo_core::dsl;
use ygo_core::import::{self, Imported};
use ygo_core::optimizer::{
    Objective, ObjectiveTerm, OptimizationReport, Optimizer, OptimizerConfig, StopReason,
};
use ygo_core::overrides::{self, Overrides};
use ygo_core::simulation::SimulationConfig;
use ygo_core::simulation::sample_hand;
use ygo_core::vulnerability::{self, VulnerabilityConfig, VulnerabilityReport};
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

    /// Arquivo de correcoes de papel, uma por linha: `chave = papel`.
    ///
    /// A chave e o passcode ou o nome em ingles. Corrige a heuristica de
    /// classificacao em todos os comandos de uma vez.
    #[arg(long, global = true, value_name = "ARQUIVO")]
    papeis: Option<PathBuf>,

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
    /// Mede de que o deck morre: dependencia de carta unica, handtraps e
    /// disputa pela Normal Summon.
    /// Transforma correcoes de papel em casos de regressao da heuristica
    #[command(
        long_about = "Le arquivos de correcao de papel e grava um arquivo de casos.\n\n\
Cada linha que voce escreveu e um julgamento humano sobre uma carta, e e \
disso que a suite de regressao vive. O caso guarda a carta inteira, o papel \
que voce afirmou e o que a heuristica respondia na hora.\n\n\
Registrar um erro conhecido nao quebra a build: o teste cobra que a resposta \
da heuristica nao MUDE, nao que ela acerte. Estragar o que funcionava quebra, \
e consertar tambem — para a melhora ficar registrada em vez de passar batida.\n\n\
Notas ja escritas no arquivo de saida sao preservadas."
    )]
    Casos {
        /// Arquivos de correcao de papel; pode repetir
        #[arg(long = "papeis-de", value_name = "ARQUIVO", required = true)]
        entradas: Vec<PathBuf>,

        /// Onde gravar os casos
        #[arg(long, default_value = "casos/papeis.json", value_name = "ARQUIVO")]
        saida: PathBuf,

        /// So mostra o que mudaria, sem gravar
        #[arg(long)]
        conferir: bool,
    },

    /// Mede sinergia por co-ocorrencia num corpus de decks
    #[command(
        long_about = "Procura pares de cartas que aparecem juntos mais do que o \
acaso explicaria, num diretorio de arquivos .ydk.\n\n\
Cada par leva um p-valor pelo teste exato de Fisher e um q-valor corrigido \
por Benjamini-Hochberg sobre todos os pares examinados. Sem essa correcao, \
5% de milhares de pares passariam por descoberta.\n\n\
O corpus e seu: aponte para uma pasta com os decks que voce tem o direito \
de usar. A ferramenta nao baixa listas de lugar nenhum."
    )]
    Sinergia {
        /// Pasta com arquivos .ydk, lida recursivamente
        diretorio: PathBuf,

        /// Minimo de decks em que uma carta precisa aparecer para ser considerada
        #[arg(long, default_value_t = 3)]
        min_decks_carta: usize,

        /// Minimo de decks em que o par precisa aparecer junto
        #[arg(long, default_value_t = 3)]
        min_decks_par: usize,

        /// Teto de falsos positivos aceito entre os pares aprovados
        #[arg(long, default_value_t = 0.05)]
        max_q: f64,

        /// Lift minimo: 2.0 e "o dobro do acaso"
        #[arg(long, default_value_t = 1.5)]
        min_lift: f64,

        /// Quantos pares mostrar
        #[arg(long, default_value_t = 30)]
        max_pares: usize,

        /// Saida em JSON
        #[arg(long)]
        json: bool,

        /// Grava a tabela para o site consumir (ex.: web/public/sinergia.json)
        #[arg(long, value_name = "ARQUIVO")]
        exportar: Option<PathBuf>,

        /// Nome do corpus, mostrado no site junto com os numeros
        #[arg(long, value_name = "TEXTO")]
        rotulo: Option<String>,
    },

    Vuln {
        /// Caminho da decklist.
        deck: PathBuf,
        /// Condicao que define "mao jogavel", na DSL. Padrao: `starter >= 1`.
        #[arg(long)]
        combo: Option<String>,
        /// Quantas maos simular.
        #[arg(long, default_value_t = 100_000)]
        iterations: usize,
        /// Emitir JSON em vez de texto.
        #[arg(long)]
        json: bool,
    },

    /// Procura trocas de uma copia que melhorem a consistencia.
    Optimize {
        /// Caminho da decklist.
        deck: PathBuf,
        /// Condicao a maximizar, na DSL. Repetivel.
        #[arg(long)]
        maximize: Vec<String>,
        /// Condicao a minimizar, na DSL. Repetivel.
        #[arg(long)]
        minimize: Vec<String>,
        /// Inclui as cartas do side deck entre as candidatas a entrar.
        #[arg(long)]
        com_side: bool,
        /// Arquivo com cartas de fora do deck que podem entrar: um passcode
        /// ou nome em ingles por linha, `#` comenta. Repetivel.
        #[arg(long, value_name = "ARQUIVO")]
        pool: Vec<PathBuf>,
        /// Teto de trocas aplicadas.
        #[arg(long, default_value_t = 5)]
        steps: usize,
        /// Perfil barato: menos iteracoes, resposta mais rapida.
        #[arg(long)]
        rapido: bool,
        /// Semente, para reproduzir a mesma busca.
        #[arg(long, default_value_t = 0xDEAD_BEEF)]
        seed: u64,
        /// Mede a mao de quem joga por segundo.
        #[arg(long)]
        segundo: bool,
        /// Aceita trocas que zeram um grupo citado no objetivo.
        #[arg(long)]
        permitir_esvaziar: bool,
        /// Emitir JSON em vez de texto.
        #[arg(long)]
        json: bool,
    },

    /// Converte uma decklist de outro formato para .ydk.
    Import {
        /// Arquivo de origem: .ydk, JSON do Tabletop Simulator ou lista textual.
        entrada: PathBuf,
        /// Onde gravar o .ydk. Sem isto, escreve na saida padrao.
        #[arg(long, short)]
        output: Option<PathBuf>,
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

        Command::Casos {
            entradas,
            saida,
            conferir,
        } => {
            // Junta tudo antes de tocar a rede: uma consulta so, e chave
            // repetida entre arquivos vira erro aqui e nao caso duplicado.
            let mut ids: Vec<CardId> = Vec::new();
            let mut nomes: Vec<String> = Vec::new();
            let mut papel_de_id: BTreeMap<CardId, ygo_core::classify::Role> = BTreeMap::new();
            let mut papel_de_nome: BTreeMap<String, ygo_core::classify::Role> = BTreeMap::new();

            for arq in &entradas {
                let txt = std::fs::read_to_string(arq)
                    .map_err(|e| format!("nao consegui ler {}: {e}", arq.display()))?;
                let ov = overrides::parse(&txt).map_err(|e| format!("{}: {e}", arq.display()))?;
                for (id, papel) in ov.por_id() {
                    if papel_de_id.insert(id, papel).is_some() {
                        return Err(format!("passcode {id} aparece em mais de um arquivo").into());
                    }
                    ids.push(id);
                }
                for (nome, papel) in ov.por_nome() {
                    if papel_de_nome.insert(nome.to_string(), papel).is_some() {
                        return Err(format!("{nome:?} aparece em mais de um arquivo").into());
                    }
                    nomes.push(nome.to_string());
                }
            }

            let cliente = ygo_data::Client::new(&cli.cache).offline(cli.offline);
            let por_id = if ids.is_empty() {
                CardDb::default()
            } else {
                cliente.ensure_cards(&ids)?.0
            };
            let por_nome = if nomes.is_empty() {
                CardDb::default()
            } else {
                cliente.ensure_by_names(&nomes)?.0
            };

            // Notas ja escritas a mao no arquivo de saida nao podem ser
            // perdidas numa regeracao: sao o unico registro do porque.
            let notas: BTreeMap<CardId, String> = std::fs::read_to_string(&saida)
                .ok()
                .and_then(|t| serde_json::from_str::<Casos>(&t).ok())
                .map(|c| {
                    c.casos
                        .into_iter()
                        .filter_map(|x| x.note.map(|n| (x.card.id, n)))
                        .collect()
                })
                .unwrap_or_default();

            let mut novos = Casos::new();
            let mut sem_carta: Vec<String> = Vec::new();

            for (id, papel) in &papel_de_id {
                match por_id.get(*id) {
                    Some(c) => novos.casos.push(Caso {
                        card: c.clone(),
                        expected: *papel,
                        heuristic: ygo_core::classify::classify(c).role,
                        note: notas.get(id).cloned(),
                    }),
                    None => sem_carta.push(format!("#{id}")),
                }
            }
            for (nome, papel) in &papel_de_nome {
                match por_nome.get_by_name(nome) {
                    Some(c) => novos.casos.push(Caso {
                        card: c.clone(),
                        expected: *papel,
                        heuristic: ygo_core::classify::classify(c).role,
                        note: notas.get(&c.id).cloned(),
                    }),
                    None => sem_carta.push(nome.clone()),
                }
            }
            novos.casos.sort_by_key(|c| c.card.id);

            if !sem_carta.is_empty() {
                // Nao e so aviso: um caso que nao virou caso e um julgamento
                // humano perdido, e em silencio a suite so fica menor.
                return Err(format!(
                    "nao achei na base: {}. Confira a grafia em ingles, ou use o passcode.",
                    sem_carta.join(", ")
                )
                .into());
            }

            let antigos: Option<Casos> = std::fs::read_to_string(&saida)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok());
            imprimir_casos(&novos, antigos.as_ref());

            if conferir {
                eprintln!("\n(--conferir: nada foi gravado)");
            } else {
                if let Some(pai) = saida.parent()
                    && !pai.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(pai)?;
                }
                std::fs::write(&saida, serde_json::to_string_pretty(&novos)? + "\n")?;
                eprintln!("\n{} caso(s) em {}.", novos.len(), saida.display());
            }
            Ok(())
        }

        Command::Sinergia {
            diretorio,
            min_decks_carta,
            min_decks_par,
            max_q,
            min_lift,
            max_pares,
            json,
            exportar,
            rotulo,
        } => {
            let arquivos = achar_ydk(&diretorio)?;
            if arquivos.is_empty() {
                return Err(format!("nenhum .ydk em {}", diretorio.display()).into());
            }

            // O .ydk ja traz passcodes, entao a mineracao inteira roda sem
            // tocar a rede. So os nomes dos pares que sobrarem precisam da
            // base, e eles sao poucas dezenas.
            let mut corpus = Corpus::new();
            let mut ilegiveis = Vec::new();
            for a in &arquivos {
                match std::fs::read_to_string(a)
                    .map_err(|e| e.to_string())
                    .and_then(|t| ydk::parse(&t).map_err(|e| e.to_string()))
                {
                    Ok(d) => corpus.add(&d),
                    Err(e) => ilegiveis.push(format!("{}: {e}", a.display())),
                }
            }

            let cfg = SynergyConfig {
                min_decks_per_card: min_decks_carta,
                min_decks_per_pair: min_decks_par,
                max_q,
                min_lift,
                max_pairs: max_pares,
            };
            let r = cooccurrence::mine(&corpus, &cfg);

            if !ilegiveis.is_empty() {
                eprintln!("{} arquivo(s) ignorado(s):", ilegiveis.len());
                for i in &ilegiveis {
                    eprintln!("  {i}");
                }
            }

            if let Some(destino) = &exportar {
                let t = SynergyTable::from_report(&r, &cfg, rotulo.clone());
                if let Some(pai) = destino.parent()
                    && !pai.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(pai)?;
                }
                std::fs::write(destino, serde_json::to_string_pretty(&t)?)
                    .map_err(|e| format!("nao consegui gravar {}: {e}", destino.display()))?;
                eprintln!(
                    "{} par(es) gravado(s) em {} (corpus de {} decks).",
                    t.pairs.len(),
                    destino.display(),
                    t.corpus_size
                );
                // Exportar uma tabela vazia e silenciosamente inutil: o site
                // carrega, nao desenha nada e a pessoa procura o erro no site.
                if t.pairs.is_empty() {
                    eprintln!(
                        "AVISO: a tabela esta vazia; o site nao vai mostrar sinergia nenhuma."
                    );
                }
            }

            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                let ids: Vec<CardId> = r
                    .pairs
                    .iter()
                    .flat_map(|p| [p.a, p.b])
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect();
                let db = if ids.is_empty() {
                    CardDb::default()
                } else {
                    ygo_data::Client::new(&cli.cache)
                        .offline(cli.offline)
                        .ensure_cards(&ids)?
                        .0
                };
                imprimir_sinergia(&r, &db, &cfg, arquivos.len());
            }
            Ok(())
        }

        Command::Vuln {
            deck,
            combo,
            iterations,
            json,
        } => {
            let (imp, db, _) = carregar(&deck, &cli.cache, cli.offline)?;
            imprimir_notas(&imp);
            let parsed = imp.deck;

            let papeis = carregar_papeis(cli.papeis.as_deref(), &parsed, &db)?;
            let (grupos, _) = analysis::groups_from_roles_with(&parsed, &db, &papeis);

            // Sem `--combo`, a pergunta e a mesma do resto da ferramenta:
            // "esta mao abre?" significa ter pelo menos um starter.
            let condicao = match &combo {
                Some(texto) => dsl::parse(texto).map_err(|e| format!("combo invalido: {e}"))?,
                None => Condition::at_least("starter", 1),
            };

            let cfg = VulnerabilityConfig::default().with_simulation(SimulationConfig {
                iterations,
                ..SimulationConfig::default()
            });

            let r = vulnerability::analyze_vulnerability(&parsed, &db, &grupos, &condicao, &cfg)?;

            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                imprimir_vulnerabilidade(&r, &condicao);
            }
            Ok(())
        }

        Command::Optimize {
            deck,
            maximize,
            minimize,
            com_side,
            pool: arquivos_pool,
            steps,
            rapido,
            seed,
            segundo,
            permitir_esvaziar,
            json,
        } => {
            let (imp, db, _) = carregar(&deck, &cli.cache, cli.offline)?;
            imprimir_notas(&imp);
            let parsed = imp.deck;

            let papeis = carregar_papeis(cli.papeis.as_deref(), &parsed, &db)?;

            // Sem objetivo explicito, persegue exatamente os dois numeros que
            // a ferramenta ja mostra em todo lugar: abrir com starter e nao
            // comprar carta morta.
            let mut objetivo = Objective::new();
            if maximize.is_empty() && minimize.is_empty() {
                objetivo = objetivo
                    .with(ObjectiveTerm::maximize(
                        "abre com starter",
                        Condition::at_least("starter", 1),
                    ))
                    .with(ObjectiveTerm::minimize(
                        "compra garnet",
                        Condition::at_least("garnet", 1),
                    ));
            } else {
                for t in &maximize {
                    let c = dsl::parse(t).map_err(|e| format!("--maximize {t:?}: {e}"))?;
                    objetivo = objetivo.with(ObjectiveTerm::maximize(t.clone(), c));
                }
                for t in &minimize {
                    let c = dsl::parse(t).map_err(|e| format!("--minimize {t:?}: {e}"))?;
                    objetivo = objetivo.with(ObjectiveTerm::minimize(t.clone(), c));
                }
            }

            let mut cfg = if rapido {
                OptimizerConfig::fast()
            } else {
                OptimizerConfig::default()
            }
            .with_seed(seed)
            .with_max_steps(steps);
            if segundo {
                cfg = cfg.going_second();
            }
            cfg.allow_emptying_groups = permitir_esvaziar;

            // O pool externo precisa das cartas na base e, principalmente,
            // nos grupos: sem grupo a carta conta zero em qualquer condicao
            // e a troca nunca parece melhora.
            let (de_arquivo, db_pool) = carregar_pool(&arquivos_pool, &cli.cache, cli.offline)?;
            let mut pool: Vec<CardId> = de_arquivo;
            if com_side {
                pool.extend(parsed.side.iter().copied());
            }
            pool.sort_unstable();
            pool.dedup();

            let db = {
                let mut juntos = db;
                for c in db_pool.iter() {
                    juntos.insert(c.clone());
                }
                juntos
            };
            // Regrupa com o pool dentro: `grupos` acima foi montado so com o
            // main, e o side ja sofria disso antes de existir `--pool`.
            let (grupos, _) =
                analysis::groups_from_roles_with_pool(&parsed, &db, &papeis, pool.iter().copied());

            let opt = Optimizer::new(&parsed, &db, &grupos, &objetivo, cfg)?;
            let relatorio = opt.hill_climb(&pool)?;

            if json {
                println!("{}", serde_json::to_string_pretty(&relatorio)?);
            } else {
                let de_fora: BTreeSet<CardId> = pool
                    .iter()
                    .copied()
                    .filter(|id| !parsed.main.contains(id))
                    .collect();
                imprimir_otimizacao(&relatorio, &db, &objetivo, &de_fora, permitir_esvaziar);
            }
            Ok(())
        }

        Command::Import { entrada, output } => {
            let (imp, _, baixadas) = carregar(&entrada, &cli.cache, cli.offline)?;
            if baixadas > 0 {
                eprintln!("({baixadas} cartas baixadas e guardadas em cache)\n");
            }
            imprimir_notas(&imp);

            let d = &imp.deck;
            eprintln!(
                "main {} / extra {} / side {}",
                d.main.len(),
                d.extra.len(),
                d.side.len()
            );

            let texto = ydk::to_ydk(d);
            match output {
                Some(caminho) => {
                    std::fs::write(&caminho, texto)?;
                    eprintln!("gravado em {}", caminho.display());
                }
                None => print!("{texto}"),
            }
            Ok(())
        }

        Command::Validate { deck } => {
            let (imp, db, _) = carregar(&deck, &cli.cache, cli.offline)?;
            imprimir_notas(&imp);
            let parsed = imp.deck;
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
            let (ia, db_a, _) = carregar(&antes, &cli.cache, cli.offline)?;
            let a = ia.deck;
            let (ib, _, _) = carregar(&depois, &cli.cache, cli.offline)?;
            let b = ib.deck;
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
            let (imp, db, _) = carregar(&deck, &cli.cache, cli.offline)?;
            imprimir_notas(&imp);
            let parsed = imp.deck;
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
            let (imp, db, baixadas) = carregar(&deck, &cli.cache, cli.offline)?;
            imprimir_notas(&imp);
            let parsed = imp.deck;
            if baixadas > 0 {
                eprintln!("({baixadas} cartas baixadas e guardadas em cache)\n");
            }

            let papeis = carregar_papeis(cli.papeis.as_deref(), &parsed, &db)?;
            let analise = analysis::analyze_with(&parsed, &db, iterations, &papeis)?;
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

/// Le a decklist em qualquer formato, resolve as cartas e decide as zonas.
///
/// Aceita `.ydk`, o JSON do Tabletop Simulator e a lista textual do
/// YGOPRODeck; o formato e detectado pelo conteudo, nao pela extensao.
fn carregar(
    caminho: &Path,
    cache: &Path,
    offline: bool,
) -> Result<(Imported, CardDb, usize), Box<dyn std::error::Error>> {
    let texto = std::fs::read_to_string(caminho)
        .map_err(|e| format!("nao consegui ler {}: {e}", caminho.display()))?;

    let bruto = import::parse(&texto).ok_or_else(|| {
        format!(
            "nao reconheci o formato de {}. Esperava um .ydk, o JSON do \
             Tabletop Simulator ou a lista textual do YGOPRODeck.",
            caminho.display()
        )
    })?;

    let client = ygo_data::Client::new(cache).offline(offline);
    let (db, baixadas) = client.ensure_for_import(&bruto)?;
    Ok((import::resolve(&bruto, &db), db, baixadas))
}

/// Mostra o que a importacao decidiu por conta propria.
/// Le o arquivo de correcoes, quando foi pedido.
///
/// Um arquivo que existe mas nao casa com nada e o caso perigoso: sem aviso,
/// a pessoa acha que corrigiu e segue lendo numeros errados. Por isso o
/// relatorio de sobras sai por stderr, junto.
fn carregar_papeis(
    caminho: Option<&Path>,
    deck: &ygo_core::deck::Deck,
    db: &CardDb,
) -> Result<Overrides, Box<dyn std::error::Error>> {
    let Some(p) = caminho else {
        return Ok(Overrides::new());
    };
    let texto =
        std::fs::read_to_string(p).map_err(|e| format!("nao consegui ler {}: {e}", p.display()))?;
    let o = overrides::parse(&texto).map_err(|e| format!("{}: {e}", p.display()))?;

    let sobrando = o.unused(deck, db);
    if !sobrando.is_empty() {
        eprintln!("Correcoes que nao casaram com nenhuma carta deste deck:");
        for (chave, linha) in &sobrando {
            eprintln!("  - linha {linha}: {chave}");
        }
        eprintln!();
    } else if !o.is_empty() {
        eprintln!("{} correcao(oes) de papel aplicada(s).\n", o.len());
    }
    Ok(o)
}

fn imprimir_notas(imp: &Imported) {
    if !imp.has_notes() {
        return;
    }
    eprintln!("Importado de {}:", imp.format.label());
    for n in &imp.notes {
        eprintln!("  - {}", n.message());
    }
    eprintln!();
}

fn nome(db: &CardDb, id: CardId) -> String {
    db.get(id)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| format!("<desconhecida {id}>"))
}

fn pct(p: f64) -> String {
    format!("{:>6.2}%", p * 100.0)
}

/// Quebra o texto em linhas de no maximo `largura`, sem cortar palavra.
///
/// Os textos de modelo das handtraps tem varias frases: impressos inteiros,
/// estouram a largura do terminal e o leitor perde a coluna.
fn quebrar(texto: &str, largura: usize) -> Vec<String> {
    let mut linhas = Vec::new();
    let mut atual = String::new();
    for palavra in texto.split_whitespace() {
        if !atual.is_empty() && atual.len() + 1 + palavra.len() > largura {
            linhas.push(std::mem::take(&mut atual));
        }
        if !atual.is_empty() {
            atual.push(' ');
        }
        atual.push_str(palavra);
    }
    if !atual.is_empty() {
        linhas.push(atual);
    }
    linhas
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

fn imprimir_vulnerabilidade(r: &VulnerabilityReport, combo: &Condition) {
    titulo("Vulnerabilidade");
    println!(
        "  mao jogavel: {}  ({})",
        pct(r.playable_rate),
        dsl::to_string(combo)
    );

    if r.playable_rate <= 0.0 {
        println!("\n  Nenhuma mao satisfaz a condicao; nao ha o que medir abaixo.");
        return;
    }

    titulo("Dependencia de carta unica");
    println!("  Fracao das maos jogaveis que param de funcionar sem a carta.");
    if r.failure_points.is_empty() {
        println!("  (nenhuma carta e insubstituivel)");
    } else {
        for f in &r.failure_points {
            let nome = f.name.as_deref().unwrap_or("<desconhecida>");
            // A marca poupa o leitor de comparar numeros: so o que passa de
            // 0.7 merece ser encarado como ponto unico de falha de verdade.
            let marca = if f.dependency >= 0.7 { "!!" } else { "  " };
            println!("  {marca} {}  {}x  {}", pct(f.dependency), f.copies, nome);
        }
    }

    titulo("Handtraps do oponente");
    for h in &r.handtraps {
        let efeito = match h.kind {
            ygo_core::vulnerability::ImpactKind::Breaks => "quebra",
            ygo_core::vulnerability::ImpactKind::Exposes => "expoe",
        };
        println!("  {}  {:<18} {efeito}", pct(h.ratio_of_playable), h.label);
        for linha in quebrar(&h.model, 68) {
            println!("      {linha}");
        }
        // Um 100% redondo quase sempre e tautologia, nao descoberta: acontece
        // quando o grupo que a handtrap ataca e o mesmo que define a mao
        // jogavel. Dizer isso evita que o numero seja lido como medicao.
        if h.ratio_of_playable >= 0.999 {
            for linha in quebrar(
                "ATENCAO: 100% porque a condicao de mao jogavel depende do \
                 grupo que esta handtrap ataca — removido o grupo inteiro, ela \
                 nunca se sustenta. E teto, nao estimativa: so vale como \
                 medida se o combo tiver caminho que dispense esse grupo.",
                68,
            ) {
                println!("      {linha}");
            }
        }
    }

    let n = &r.normal_summon;
    titulo("Disputa pela Normal Summon");
    println!(
        "  {} cartas distintas, {} copias competindo em mao de {}",
        n.cards.len(),
        n.competing_copies,
        n.hand_size
    );
    println!("  nenhuma na mao:      {}", pct(n.chance_none));
    println!("  exatamente uma:      {}", pct(n.chance_exactly_one));
    println!(
        "  duas ou mais:        {}  <- uma delas nasce morta",
        pct(n.chance_two_or_more)
    );
    println!("  copias mortas/mao:   {:.2}", n.expected_dead_copies);
}

fn imprimir_otimizacao(
    r: &OptimizationReport,
    db: &CardDb,
    objetivo: &Objective,
    // Candidatas que nao estavam no main; dizem se houve pool externo.
    de_fora: &BTreeSet<CardId>,
    permitir_esvaziar: bool,
) {
    let nome = |id: CardId| {
        db.get(id)
            .map(|c| c.name.as_str())
            .unwrap_or("<desconhecida>")
            .to_string()
    };

    titulo("Otimizacao");
    println!("  objetivo:");
    for t in &objetivo.terms {
        let sinal = if t.weight >= 0.0 { "max" } else { "min" };
        println!("    {sinal}  {}", t.label);
    }
    println!(
        "  candidatas a entrar: {}",
        if de_fora.is_empty() {
            "as que ja estao no main (ajuste de ratios)".to_string()
        } else {
            format!("{} carta(s) de fora, mais as do main", de_fora.len())
        }
    );

    if !r.improved() {
        println!(
            "\n  Nenhuma troca melhorou o deck. {}",
            motivo(r.stopped_because)
        );
        return;
    }

    titulo("Trocas aplicadas");
    for (i, s) in r.steps.iter().enumerate() {
        // Marca a carta que nao estava no deck: a diferenca entre "mexi no
        // ratio" e "comprei carta nova" muda o que a sugestao custa.
        let marca = if de_fora.contains(&s.swap.add) {
            "  (de fora)"
        } else {
            ""
        };
        println!(
            "  {}. -1 {}  ->  +1 {}{marca}",
            i + 1,
            nome(s.swap.remove),
            nome(s.swap.add)
        );
        println!(
            "     score {:+.4} (margem {:.4}, {} maos)",
            s.score_delta, s.score_margin, s.iterations
        );
        for t in &s.terms {
            // A marca separa o que sobreviveu ao ruido do que e empate: sem
            // ela, um ganho de 0.1% com margem de 0.4% parece resultado.
            let marca = if t.significant() { "*" } else { " " };
            println!(
                "     {marca} {:<22} {:>7.2}% -> {:>7.2}%  ({:+.2} pp)",
                t.label,
                t.before * 100.0,
                t.after * 100.0,
                t.delta * 100.0
            );
        }
        if !s.emptied_groups.is_empty() {
            println!("     ATENCAO: zera o grupo {}", s.emptied_groups.join(", "));
        }
    }

    titulo("Resultado");
    println!(
        "  score {:.4} -> {:.4}  ({:+.4})",
        r.initial_score,
        r.final_score,
        r.score_delta()
    );
    println!("  parou porque: {}", motivo(r.stopped_because));
    // Sem isto, parar com uma copia de garnet ainda no deck parece bug: o
    // otimizador recusou a troca, nao deixou de encontra-la.
    if !permitir_esvaziar && r.stopped_because == StopReason::NoImprovement {
        println!("  (trocas que zerariam um grupo do objetivo foram descartadas;");
        println!("   use --permitir-esvaziar para considera-las)");
    }
    println!("\n  * delta maior que a margem de erro; o resto e empate estatistico.");
}

fn motivo(s: StopReason) -> &'static str {
    match s {
        StopReason::NoImprovement => "nenhuma troca vizinha melhorou o score",
        StopReason::WithinNoise => "o ganho restante nao se distingue do ruido",
        StopReason::StepLimit => "bateu no teto de trocas (--steps)",
        StopReason::NoCandidates => {
            "nao sobrou troca legal (o limite de copias conta main, side e extra juntos)"
        }
    }
}

/// Todos os .ydk sob um diretorio, inclusive em subpastas.
///
/// Recursivo porque e assim que decks ficam guardados: por formato, por
/// arquetipo, por data. Uma busca so no primeiro nivel acharia nada na
/// maioria das pastas reais e a pessoa concluiria que a ferramenta e que
/// esta quebrada.
fn achar_ydk(raiz: &Path) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let mut achados = Vec::new();
    let mut pilha = vec![raiz.to_path_buf()];
    while let Some(dir) = pilha.pop() {
        let entradas = std::fs::read_dir(&dir)
            .map_err(|e| format!("nao consegui ler {}: {e}", dir.display()))?;
        for e in entradas {
            let caminho = e?.path();
            if caminho.is_dir() {
                pilha.push(caminho);
            } else if caminho
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ydk"))
            {
                achados.push(caminho);
            }
        }
    }
    achados.sort();
    Ok(achados)
}

fn imprimir_sinergia(r: &SynergyReport, db: &CardDb, cfg: &SynergyConfig, arquivos: usize) {
    titulo("Sinergia por co-ocorrencia");

    println!(
        "{} decks lidos de {} arquivo(s); {} cartas em {}+ decks; {} pares examinados.",
        r.corpus_size, arquivos, r.cards_considered, cfg.min_decks_per_card, r.pairs_tested
    );
    println!();

    match r.veredito {
        Veredito::CorpusPequenoDemais => {
            let piso = cooccurrence::decks_necessarios(r.cards_considered, cfg.max_q);
            println!("Nao da para concluir nada deste corpus.");
            println!();
            for l in quebrar(
                "Nao e que as cartas nao combinem: e que com este numero de decks nem um \
                 par perfeito, presente em metade das listas e sempre junto, alcancaria o \
                 corte depois de corrigir pelos pares examinados.",
                68,
            ) {
                println!("  {l}");
            }
            println!();
            if piso != usize::MAX {
                println!("  Piso otimista: cerca de {piso} decks, e provavelmente mais.");
            }
        }
        Veredito::NadaAcimaDoAcaso => {
            println!("Nenhum par acima do acaso.");
            println!();
            for l in quebrar(
                "Aqui o corpus da conta do recado, entao a resposta tem conteudo: as cartas \
                 destes decks nao se agrupam de forma consistente. Decks muito parecidos \
                 entre si ou muito diferentes uns dos outros produzem esse resultado.",
                68,
            ) {
                println!("  {l}");
            }
        }
        Veredito::Encontrou => {
            println!(
                "{} par(es) com q <= {:.3} e lift >= {:.1}:",
                r.pairs.len(),
                cfg.max_q,
                cfg.min_lift
            );
            println!();
            for p in &r.pairs {
                println!("  {}", nome_de(db, p.a));
                println!("  + {}", nome_de(db, p.b));
                println!(
                    "      lift {:.1}x   juntos em {} de {} decks (esperado {:.1})   q={:.2e}",
                    p.lift, p.decks_both, r.corpus_size, p.expected_both, p.q_value
                );
                println!();
            }
            for l in quebrar(
                "lift e o tamanho do efeito: 3,0 e tres vezes mais junto do que o acaso daria. \
                 q e a chance de o par ser ruido, ja corrigida pelo numero de pares examinados. \
                 Co-ocorrencia nao e causa: duas cartas podem andar juntas por fazerem parte do \
                 mesmo pacote, sem interagirem entre si.",
                68,
            ) {
                println!("  {l}");
            }
        }
    }
}

fn nome_de(db: &CardDb, id: CardId) -> String {
    db.get(id)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| format!("#{id}"))
}

/// Mostra o estado dos casos e, quando ha arquivo anterior, o que mudou.
fn imprimir_casos(novos: &Casos, antigos: Option<&Casos>) {
    titulo("Casos de papel");

    let r = casos::avaliar(novos);
    println!(
        "{} caso(s); a heuristica concorda com voce em {} ({:.0}%).",
        r.total,
        r.acertos,
        r.acuracia() * 100.0
    );
    if r.total > r.acertos {
        println!(
            "{} erro(s) conhecido(s), registrados como tal.",
            r.total - r.acertos
        );
    }

    // O relatorio que importa e contra o arquivo que ja estava no disco: e
    // ele que o teste usa, e e dele que a build vai reclamar.
    if let Some(velho) = antigos {
        let antes: BTreeMap<u32, &Caso> = velho.casos.iter().map(|c| (c.card.id, c)).collect();
        let mut mudancas: Vec<String> = Vec::new();
        let mut novos_casos = 0usize;

        for c in &novos.casos {
            match antes.get(&c.card.id) {
                None => novos_casos += 1,
                Some(v) if v.heuristic != c.heuristic => {
                    let m = if c.heuristic == c.expected {
                        Mudanca::Corrigiu
                    } else if v.heuristic == c.expected {
                        Mudanca::Quebrou
                    } else {
                        Mudanca::TrocouDeErro
                    };
                    mudancas.push(format!(
                        "  {} — {}: {} -> {} (voce disse {})",
                        c.card.name,
                        m.label(),
                        v.heuristic.label(),
                        c.heuristic.label(),
                        c.expected.label()
                    ));
                }
                Some(_) => {}
            }
        }

        let sumiram: Vec<&str> = velho
            .casos
            .iter()
            .filter(|v| !novos.casos.iter().any(|c| c.card.id == v.card.id))
            .map(|v| v.card.name.as_str())
            .collect();

        println!();
        if novos_casos > 0 {
            println!("{novos_casos} caso(s) novo(s).");
        }
        if !sumiram.is_empty() {
            println!("saíram dos arquivos de correcao: {}", sumiram.join(", "));
        }
        if mudancas.is_empty() {
            println!("Nenhuma resposta da heuristica mudou.");
        } else {
            println!("A heuristica mudou de resposta em {}:", mudancas.len());
            for m in &mudancas {
                println!("{m}");
            }
        }
    }

    if !r.estavel() {
        println!();
        for l in quebrar(
            "As divergencias acima sao contra o que estava gravado. Gravar de novo aceita \
             o estado atual como a nova referencia — confira se a mudanca era a que voce \
             queria antes de fazer isso.",
            68,
        ) {
            println!("  {l}");
        }
    }
}

/// Le os arquivos de pool e resolve as cartas.
///
/// Uma linha e um passcode ou um nome em ingles; `#` comenta o resto da
/// linha. Mesmo formato das correcoes de papel, sem o `= papel`, para nao
/// haver duas sintaxes de "lista de cartas" no mesmo programa.
///
/// Chave que nao resolve e erro e nao aviso: um pool com metade das cartas
/// produz uma resposta plausivel e errada, e a pessoa nao teria como saber
/// que faltou gente na disputa.
fn carregar_pool(
    arquivos: &[PathBuf],
    cache: &Path,
    offline: bool,
) -> Result<(Vec<CardId>, CardDb), Box<dyn std::error::Error>> {
    if arquivos.is_empty() {
        return Ok((Vec::new(), CardDb::default()));
    }

    let mut ids: Vec<CardId> = Vec::new();
    let mut nomes: Vec<String> = Vec::new();
    for arq in arquivos {
        let txt = std::fs::read_to_string(arq)
            .map_err(|e| format!("nao consegui ler {}: {e}", arq.display()))?;
        for (n, linha) in txt.lines().enumerate() {
            let chave = linha.split('#').next().unwrap_or("").trim();
            if chave.is_empty() {
                continue;
            }
            match chave.parse::<CardId>() {
                Ok(id) => ids.push(id),
                Err(_) => {
                    if chave.contains('=') {
                        return Err(format!(
                            "{}:{}: isto parece uma correcao de papel, nao um pool. \
                             Use `--papeis` para corrigir papel.",
                            arq.display(),
                            n + 1
                        )
                        .into());
                    }
                    nomes.push(chave.to_string());
                }
            }
        }
    }

    let cliente = ygo_data::Client::new(cache).offline(offline);
    let mut db = CardDb::default();
    let mut faltaram: Vec<String> = Vec::new();
    let mut resolvidos: Vec<CardId> = Vec::new();

    if !ids.is_empty() {
        let (d, _) = cliente.ensure_cards(&ids)?;
        for id in &ids {
            match d.get(*id) {
                Some(c) => {
                    resolvidos.push(c.id);
                    db.insert(c.clone());
                }
                None => faltaram.push(format!("#{id}")),
            }
        }
    }
    if !nomes.is_empty() {
        let (d, _) = cliente.ensure_by_names(&nomes)?;
        for nome in &nomes {
            match d.get_by_name(nome) {
                Some(c) => {
                    resolvidos.push(c.id);
                    db.insert(c.clone());
                }
                None => faltaram.push(nome.clone()),
            }
        }
    }

    if !faltaram.is_empty() {
        return Err(format!(
            "pool: nao achei {}. Confira a grafia em ingles, ou use o passcode.",
            faltaram.join(", ")
        )
        .into());
    }

    resolvidos.sort_unstable();
    resolvidos.dedup();
    Ok((resolvidos, db))
}
