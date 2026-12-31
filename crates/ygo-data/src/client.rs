//! Cliente HTTP com cache em disco.
//!
//! A estrategia e buscar apenas os passcodes que o deck usa, nao o dump inteiro
//! da API (que passa de 13 mil cartas): a primeira execucao de um deck custa uma
//! requisicao, e as seguintes nao custam nenhuma.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use ygo_core::card::{Card, CardId};
use ygo_core::db::{CardDb, normalize_name};
use ygo_core::import::Import;

use crate::api::ApiResponse;

const DEFAULT_BASE_URL: &str = "https://db.ygoprodeck.com/api/v7/cardinfo.php";

/// Quantos passcodes por requisicao.
///
/// A API aceita listas longas, mas lotes moderados evitam URLs gigantes e
/// respeitam o limite de uso do servico.
const BATCH: usize = 100;

/// Quantos nomes por requisicao.
///
/// Bem menor que o lote de passcodes porque nome e longo: 25 nomes com
/// percent-encoding ficam numa URL confortavel, e a API aceita vario(s)
/// separados por `|`.
const NAME_BATCH: usize = 25;

#[derive(Debug, Error)]
pub enum DataError {
    #[error("falha de rede ao consultar a API: {0}")]
    Http(String),

    #[error("a API respondeu com status {0}")]
    Status(u16),

    #[error("resposta da API em formato inesperado: {0}")]
    Decode(#[from] serde_json::Error),

    #[error("erro de disco em {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

type Result<T> = std::result::Result<T, DataError>;

/// O arquivo de cache: um mapa de passcode para carta.
///
/// A chave inclui as artes alternativas, entao um `.ydk` que referencia a arte
/// alternativa acerta o cache do mesmo jeito.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    cards: HashMap<CardId, Card>,
}

/// Cliente da YGOPRODeck.
#[derive(Debug, Clone)]
pub struct Client {
    base_url: String,
    cache_path: PathBuf,
    /// Quando `true`, nunca vai a rede: so responde o que ja esta em cache.
    offline: bool,
}

impl Client {
    /// Cria um cliente que guarda o cache em `cache_dir/cards.json`.
    pub fn new(cache_dir: impl AsRef<Path>) -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_string(),
            cache_path: cache_dir.as_ref().join("cards.json"),
            offline: false,
        }
    }

    /// Aponta para outra URL. Usado nos testes com servidor local.
    pub fn with_base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = url.into();
        self
    }

    /// Impede qualquer acesso a rede.
    pub fn offline(mut self, offline: bool) -> Self {
        self.offline = offline;
        self
    }

    pub fn cache_path(&self) -> &Path {
        &self.cache_path
    }

    /// Garante que todos os `ids` estejam disponiveis, buscando o que falta.
    ///
    /// Devolve a base pronta para uso e quantas cartas vieram da rede, para o
    /// CLI poder avisar o usuario que a primeira execucao e mais lenta.
    pub fn ensure_cards(&self, ids: &[CardId]) -> Result<(CardDb, usize)> {
        let mut cache = self.read_cache()?;

        let mut faltando: Vec<CardId> = ids
            .iter()
            .copied()
            .filter(|id| !cache.cards.contains_key(id))
            .collect();
        faltando.sort_unstable();
        faltando.dedup();

        let mut baixadas = 0;
        if !faltando.is_empty() && !self.offline {
            for lote in faltando.chunks(BATCH) {
                let resposta = self.fetch(lote)?;
                for api_card in &resposta.data {
                    let card = api_card.to_card();
                    // Indexa sob todos os passcodes conhecidos da carta.
                    for id in api_card.all_ids() {
                        cache.cards.insert(id, card.clone());
                    }
                    baixadas += 1;
                }
            }
            self.write_cache(&cache)?;
        }

        let db: CardDb = ids
            .iter()
            .filter_map(|id| cache.cards.get(id).cloned())
            .collect();

        Ok((db, baixadas))
    }

    /// Busca um lote de passcodes.
    ///
    /// Um 400 aqui normalmente significa que nenhum dos ids existe, o que nao e
    /// erro fatal: o chamador trata como carta desconhecida.
    /// Garante que as cartas citadas numa importacao estejam disponiveis,
    /// resolvendo tanto passcodes quanto nomes.
    ///
    /// E o caminho da lista textual: ali so existe o nome, e a zona de cada
    /// carta so pode ser decidida depois de conhecer a moldura.
    pub fn ensure_for_import(&self, import: &Import) -> Result<(CardDb, usize)> {
        let ids = ygo_core::import::ids(import);
        let nomes = ygo_core::import::names(import);

        let (por_id, baixadas_id) = self.ensure_cards(&ids)?;
        let (por_nome, baixadas_nome) = self.ensure_by_names(&nomes)?;

        // Junta as duas bases numa so; `insert` refaz o indice de nomes.
        let mut db = CardDb::new();
        for c in por_id.iter().chain(por_nome.iter()) {
            db.insert(c.clone());
        }
        Ok((db, baixadas_id + baixadas_nome))
    }

    /// Busca cartas pelo nome exato, em lote.
    ///
    /// Um nome inexistente nao derruba o lote: a API devolve os validos e
    /// omite o resto. Quem chamou descobre o que faltou pela base devolvida,
    /// que simplesmente nao tera aquela carta.
    pub fn ensure_by_names(&self, nomes: &[String]) -> Result<(CardDb, usize)> {
        let mut cache = self.read_cache()?;

        // O cache guarda a mesma carta sob cada arte alternativa, e entradas
        // escritas por consultas diferentes podem discordar no campo `id`.
        // Iterar um HashMap deixaria o passcode escolhido a merce da ordem de
        // iteracao: o mesmo deck importado duas vezes poderia sair com
        // passcodes diferentes, e um `diff` acusaria troca de carta que nunca
        // houve. Ficar com o menor resolve as duas coisas de uma vez, porque e
        // deterministico e porque a arte alternativa recebe passcode posterior
        // ao da impressao original.
        let mut por_nome: HashMap<String, CardId> = HashMap::new();
        for c in cache.cards.values() {
            por_nome
                .entry(normalize_name(&c.name))
                .and_modify(|atual| *atual = (*atual).min(c.id))
                .or_insert(c.id);
        }

        let faltando: Vec<&String> = nomes
            .iter()
            .filter(|n| !por_nome.contains_key(&normalize_name(n)))
            .collect();

        let mut baixadas = 0;
        if !faltando.is_empty() && !self.offline {
            for lote in faltando.chunks(NAME_BATCH) {
                let juntos: Vec<&str> = lote.iter().map(|s| s.as_str()).collect();
                let resposta = self.fetch_by_name(&juntos)?;
                for api_card in &resposta.data {
                    let card = api_card.to_card();
                    por_nome.insert(normalize_name(&card.name), card.id);
                    for id in api_card.all_ids() {
                        cache.cards.insert(id, card.clone());
                    }
                    baixadas += 1;
                }
            }
            self.write_cache(&cache)?;
        }

        let mut db = CardDb::new();
        for n in nomes {
            if let Some(id) = por_nome.get(&normalize_name(n))
                && let Some(c) = cache.cards.get(id)
            {
                db.insert(c.clone());
            }
        }
        Ok((db, baixadas))
    }

    /// Consulta por nome. A API aceita varios separados por `|`.
    fn fetch_by_name(&self, nomes: &[&str]) -> Result<ApiResponse> {
        let url = format!(
            "{}?name={}",
            self.base_url,
            percent_encode(&nomes.join("|"))
        );
        self.request(&url)
    }

    fn fetch(&self, ids: &[CardId]) -> Result<ApiResponse> {
        let lista = ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        self.request(&format!("{}?id={}", self.base_url, lista))
    }

    /// Faz a requisicao e interpreta a resposta.
    ///
    /// Um 400 vira lista vazia em vez de erro: a API responde assim quando
    /// nenhum item do lote existe, e isso e resultado legitimo para quem
    /// importa uma lista com uma carta desconhecida.
    fn request(&self, url: &str) -> Result<ApiResponse> {
        match ureq::get(url).call() {
            Ok(mut resp) => {
                let body = resp
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| DataError::Http(e.to_string()))?;
                // A API responde `{"error": "..."}` quando nao acha nada;
                // desserializar com `data` opcional ja devolve lista vazia.
                Ok(serde_json::from_str(body.trim())?)
            }
            Err(ureq::Error::StatusCode(400)) => Ok(ApiResponse { data: vec![] }),
            Err(ureq::Error::StatusCode(code)) => Err(DataError::Status(code)),
            Err(e) => Err(DataError::Http(e.to_string())),
        }
    }

    fn read_cache(&self) -> Result<Cache> {
        if !self.cache_path.exists() {
            return Ok(Cache::default());
        }
        let texto = fs::read_to_string(&self.cache_path).map_err(|source| DataError::Io {
            path: self.cache_path.clone(),
            source,
        })?;
        // Cache corrompido nao e motivo para falhar: descarta e rebusca.
        Ok(serde_json::from_str(&texto).unwrap_or_default())
    }

    fn write_cache(&self, cache: &Cache) -> Result<()> {
        if let Some(dir) = self.cache_path.parent() {
            fs::create_dir_all(dir).map_err(|source| DataError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        let texto = serde_json::to_string(cache)?;
        fs::write(&self.cache_path, texto).map_err(|source| DataError::Io {
            path: self.cache_path.clone(),
            source,
        })
    }
}

/// Percent-encoding do que vai na query string.
///
/// Escrito a mao para nao arrastar uma dependencia so por isso. Nomes de carta
/// trazem espaco, `&`, aspas e virgula — `Ash Blossom & Joyous Spring`,
/// `Maxx "C"`, `Diabell, Queen of the White Forest` — e sem escapar o `&`
/// a API leria o resto do nome como outro parametro.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            outro => out.push_str(&format!("%{outro:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ygo_core::card::{Frame, Supertype};

    fn temp_dir(nome: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ygo-data-test-{nome}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn carta(id: CardId) -> Card {
        Card {
            id,
            name: format!("Carta {id}"),
            supertype: Supertype::Monster,
            frame: Frame::Effect,
            desc: "texto".into(),
            archetype: None,
            attribute: None,
            race: None,
            level: Some(4),
            atk: Some(1000),
            def: Some(1000),
            limit: None,
        }
    }

    fn semear_cache(dir: &Path, cartas: &[Card]) {
        let cache = Cache {
            cards: cartas.iter().map(|c| (c.id, c.clone())).collect(),
        };
        fs::write(
            dir.join("cards.json"),
            serde_json::to_string(&cache).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn le_do_cache_sem_tocar_a_rede() {
        let dir = temp_dir("le-cache");
        semear_cache(&dir, &[carta(1), carta(2)]);

        // `offline` garante que um acesso a rede viraria falha visivel.
        let client = Client::new(&dir).offline(true);
        let (db, baixadas) = client.ensure_cards(&[1, 2]).unwrap();

        assert_eq!(db.len(), 2);
        assert_eq!(baixadas, 0);
        assert_eq!(db.get(1).unwrap().name, "Carta 1");
    }

    #[test]
    fn cache_ausente_comeca_vazio() {
        let dir = temp_dir("sem-cache");
        let client = Client::new(&dir).offline(true);
        let (db, _) = client.ensure_cards(&[1]).unwrap();
        assert!(db.is_empty());
    }

    #[test]
    fn cache_corrompido_nao_derruba_o_programa() {
        let dir = temp_dir("corrompido");
        fs::write(dir.join("cards.json"), "{ isto nao e json }").unwrap();

        let client = Client::new(&dir).offline(true);
        let (db, _) = client.ensure_cards(&[1]).unwrap();
        assert!(db.is_empty(), "deveria degradar para cache vazio");
    }

    #[test]
    fn offline_nao_inventa_cartas_que_faltam() {
        let dir = temp_dir("offline-parcial");
        semear_cache(&dir, &[carta(1)]);

        let client = Client::new(&dir).offline(true);
        let (db, _) = client.ensure_cards(&[1, 999]).unwrap();

        assert_eq!(db.len(), 1);
        assert_eq!(db.missing(&[1, 999]), vec![999]);
    }

    #[test]
    fn ids_repetidos_nao_duplicam_a_busca() {
        let dir = temp_dir("repetidos");
        semear_cache(&dir, &[carta(1)]);
        let client = Client::new(&dir).offline(true);
        let (db, _) = client.ensure_cards(&[1, 1, 1]).unwrap();
        assert_eq!(db.len(), 1);
    }

    #[test]
    fn cache_path_fica_dentro_do_diretorio_pedido() {
        let dir = temp_dir("caminho");
        let client = Client::new(&dir);
        assert_eq!(client.cache_path(), dir.join("cards.json"));
    }
}
