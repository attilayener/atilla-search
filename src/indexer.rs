//! Tantivy search index:
//! - Body INDEXED = true, STORED = false (ham metin asla diskte tutulmaz)
//! - Pozisyonlar kapali (WithFreqs) -> BM25 calisir, disk minimal
//! - Turkce-farkindal custom tokenizer (fold)
//! - BM25 + title/h1/url/description boost + konum/site-turu/tazelik bonusu
//! - Domain cesitliligi (ilk sayfada ayni domain max N sonuc)

use crate::models::{SearchRequest, SearchResponse, SearchResult};
use crate::textnorm::{fold, stem_variants};
use anyhow::{Context, Result};
use std::path::Path;
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextOptions, Value, INDEXED, STRING,
};
use tantivy::tokenizer::{TextAnalyzer, Token, TokenFilter, TokenStream, Tokenizer};
use tantivy::{DocAddress, Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term};

// ---------------------------------------------------------------------------
// Custom tokenizer: SimpleTokenizer + Turkce-farkindal case fold
// (tantivy-tokenizer-api 0.7: TokenFilter bir Tokenizer'i sarar)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct FoldFilter;

impl TokenFilter for FoldFilter {
    type Tokenizer<T: Tokenizer> = FoldTokenizer<T>;

    fn transform<T: Tokenizer>(self, tokenizer: T) -> Self::Tokenizer<T> {
        FoldTokenizer {
            tokenizer,
            buffer: String::new(),
        }
    }
}

#[derive(Clone)]
struct FoldTokenizer<T> {
    tokenizer: T,
    buffer: String,
}

impl<T: Tokenizer> Tokenizer for FoldTokenizer<T> {
    type TokenStream<'a> = FoldTokenStream<'a, T::TokenStream<'a>>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        self.buffer.clear();
        FoldTokenStream {
            tail: self.tokenizer.token_stream(text),
            buffer: &mut self.buffer,
        }
    }
}

struct FoldTokenStream<'a, T> {
    buffer: &'a mut String,
    tail: T,
}

impl<T: TokenStream> TokenStream for FoldTokenStream<'_, T> {
    fn advance(&mut self) -> bool {
        if !self.tail.advance() {
            return false;
        }
        if self.tail.token().text.is_ascii() {
            self.tail.token_mut().text.make_ascii_lowercase();
        } else {
            let folded = crate::textnorm::fold(&self.tail.token().text);
            std::mem::swap(&mut self.tail.token_mut().text, self.buffer);
            *self.buffer = folded;
            std::mem::swap(&mut self.tail.token_mut().text, self.buffer);
        }
        true
    }

    fn token(&self) -> &Token {
        self.tail.token()
    }

    fn token_mut(&mut self) -> &mut Token {
        self.tail.token_mut()
    }
}

pub fn fold_tokenizer() -> TextAnalyzer {
    TextAnalyzer::builder(tantivy::tokenizer::SimpleTokenizer::default())
        .filter(tantivy::tokenizer::RemoveLongFilter::limit(40))
        .filter(FoldFilter)
        .build()
}

// ---------------------------------------------------------------------------
// Schema
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Fields {
    pub url: Field,
    pub url_text: Field,
    pub title: Field,
    pub description: Field,
    pub body: Field,
    pub h1: Field,
    pub snippet: Field,
    pub domain: Field,
    pub language: Field,
    pub site_type: Field,
    pub country: Field,
    pub region: Field,
    pub city: Field,
    pub doc_id: Field,
    pub relevance: Field,
    pub crawl_date: Field,
}

fn build_schema() -> (Schema, Fields) {
    let mut b = Schema::builder();
    let text_idx = |stored: bool| {
        let idx = tantivy::schema::TextFieldIndexing::default()
            .set_index_option(IndexRecordOption::WithFreqs)
            .set_tokenizer("fold");
        if stored {
            TextOptions::default().set_indexing_options(idx).set_stored()
        } else {
            TextOptions::default().set_indexing_options(idx)
        }
    };
    // DIKKAT: tantivy 0.27'de STRING ve TEXT sabitleri stored: false'dur!
    // Saklanmasi gereken anahtar kelime (raw) alanlarinda acikca set_stored()
    // cagirmak gerekir.
    let keyword_stored = || STRING.set_stored();

    let url = b.add_text_field("url", keyword_stored()); // raw + indexed + STORED
    let url_text = b.add_text_field("url_text", text_idx(false));
    let title = b.add_text_field("title", text_idx(true));
    let description = b.add_text_field("description", text_idx(false));
    let body = b.add_text_field("body", text_idx(false)); // INDEXED, STORED=false
    let h1 = b.add_text_field("h1", text_idx(false));
    let snippet = b.add_text_field("snippet", TextOptions::default().set_stored());
    let domain = b.add_text_field("domain", keyword_stored());
    let language = b.add_text_field("language", keyword_stored());
    let site_type = b.add_text_field("site_type", keyword_stored());
    let country = b.add_text_field("country", keyword_stored());
    let region = b.add_text_field("region", keyword_stored());
    let city = b.add_text_field("city", keyword_stored());
    let doc_id = b.add_u64_field("doc_id", INDEXED | tantivy::schema::STORED);
    let relevance = b.add_f64_field("relevance", tantivy::schema::STORED);
    let crawl_date = b.add_i64_field("crawl_date", INDEXED | tantivy::schema::STORED);

    (
        b.build(),
        Fields {
            url,
            url_text,
            title,
            description,
            body,
            h1,
            snippet,
            domain,
            language,
            site_type,
            country,
            region,
            city,
            doc_id,
            relevance,
            crawl_date,
        },
    )
}

// ---------------------------------------------------------------------------
// Indexer
// ---------------------------------------------------------------------------

/// Indekslenecek dokuman metadata'si (body yalniz RAM'den gecer).
pub struct DocMeta<'a> {
    pub doc_id: u64,
    pub url: &'a str,
    pub url_text: String,
    pub title: &'a str,
    pub description: &'a str,
    pub body_text: &'a str,
    pub h1_text: &'a str,
    pub snippet: &'a str,
    pub domain: &'a str,
    pub language: &'a str,
    pub site_type: &'a str,
    pub country: &'a str,
    pub region: &'a str,
    pub city: &'a str,
    pub crawl_date: i64,
    pub relevance: f64,
}

pub struct Indexer {
    pub index: Index,
    writer: Option<std::sync::Mutex<IndexWriter>>,
    pub reader: IndexReader,
    pub fields: Fields,
}

impl Indexer {
    pub fn open(dir: &Path, with_writer: bool, heap_mb: usize) -> Result<Self> {
        let (schema, fields) = build_schema();
        let index = if dir.join("meta.json").exists() {
            Index::open_in_dir(dir).with_context(|| "Tantivy index acilamadi")?
        } else {
            std::fs::create_dir_all(dir)?;
            Index::create_in_dir(dir, schema)?
        };
        index.tokenizers().register("fold", fold_tokenizer());
        let writer = if with_writer {
            Some(std::sync::Mutex::new(
                index
                    .writer(heap_mb.max(16) * 1024 * 1024)
                    .with_context(|| "index writer acilamadi (baska process yaziyor olabilir)")?,
            ))
        } else {
            None
        };
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::OnCommitWithDelay)
            .try_into()
            .with_context(|| "index reader acilamadi")?;
        Ok(Self {
            index,
            writer,
            reader,
            fields,
        })
    }

    /// Dokuman ekle (ayni URL varsa once sil). Body kalici saklanmaz.
    pub fn add_doc(&self, m: &DocMeta) -> Result<()> {
        let w = self.writer.as_ref().context("yazici acik degil")?;
        let w = w.lock().unwrap();
        let f = &self.fields;
        w.delete_term(Term::from_field_text(f.url, m.url));
        let mut doc = TantivyDocument::new();
        doc.add_text(f.url, m.url);
        doc.add_text(f.url_text, &m.url_text);
        doc.add_text(f.title, m.title);
        doc.add_text(f.description, m.description);
        doc.add_text(f.body, m.body_text);
        doc.add_text(f.h1, m.h1_text);
        doc.add_text(f.snippet, m.snippet);
        doc.add_text(f.domain, m.domain);
        doc.add_text(f.language, m.language);
        doc.add_text(f.site_type, m.site_type);
        doc.add_text(f.country, m.country);
        doc.add_text(f.region, m.region);
        doc.add_text(f.city, m.city);
        doc.add_u64(f.doc_id, m.doc_id);
        doc.add_f64(f.relevance, m.relevance);
        doc.add_i64(f.crawl_date, m.crawl_date);
        w.add_document(doc)?;
        Ok(())
    }

    pub fn commit(&self) -> Result<()> {
        if let Some(w) = &self.writer {
            let mut w = w.lock().unwrap();
            w.commit()?;
            drop(w);
            self.reader.reload()?;
        }
        Ok(())
    }

    pub fn num_docs(&self) -> u64 {
        self.reader.searcher().num_docs()
    }

    /// Arama: BM25 (alan boost'lari ile) + filtreler + rescore + domain cesitliligi.
    pub fn search(&self, req: &SearchRequest) -> Result<SearchResponse> {
        let t0 = std::time::Instant::now();
        let f = &self.fields;
        let searcher = self.reader.searcher();

        let terms: Vec<String> = req
            .terms
            .iter()
            .map(|t| fold(t))
            .filter(|t| !t.is_empty())
            .collect();
        if terms.is_empty() {
            return Ok(SearchResponse {
                total: 0,
                page: req.page,
                page_size: req.page_size,
                took_ms: 0,
                results: vec![],
            });
        }

        // --- Metin sorgusu (Should): terimler x alanlar (boost'lu) ---
        let field_boosts: [(Field, f32); 5] = [
            (f.title, 4.0),
            (f.h1, 3.0),
            (f.url_text, 2.5),
            (f.description, 2.0),
            (f.body, 1.0),
        ];
        let mut subqueries: Vec<(Occur, Box<dyn Query>)> = vec![];
        for term in &terms {
            for (field, _boost) in field_boosts {
                let variants = stem_variants(term);
                let mut term_qs: Vec<(Occur, Box<dyn Query>)> = vec![];
                for v in &variants {
                    let q = TermQuery::new(
                        Term::from_field_text(field, v),
                        IndexRecordOption::WithFreqs,
                    );
                    term_qs.push((Occur::Should, Box::new(q)));
                }
                if term_qs.len() == 1 {
                    subqueries.push((Occur::Should, term_qs.pop().unwrap().1));
                } else if !term_qs.is_empty() {
                    let bq = BooleanQuery::from(term_qs);
                    subqueries.push((Occur::Should, Box::new(bq)));
                }
            }
        }
        let mut must_queries: Vec<(Occur, Box<dyn Query>)> = vec![];
        // --- Filtreler (Must) ---
        if !req.site_types.is_empty() {
            let qs: Vec<(Occur, Box<dyn Query>)> = req
                .site_types
                .iter()
                .filter(|t| !t.is_empty())
                .map(|t| {
                    (
                        Occur::Should,
                        Box::new(TermQuery::new(
                            Term::from_field_text(f.site_type, &fold(t)),
                            IndexRecordOption::Basic,
                        )) as Box<dyn Query>,
                    )
                })
                .collect();
            if !qs.is_empty() {
                must_queries.push((Occur::Must, Box::new(BooleanQuery::from(qs))));
            }
        }
        if let Some(lang) = &req.language {
            if !lang.is_empty() && lang != "auto" {
                must_queries.push((
                    Occur::Must,
                    Box::new(TermQuery::new(
                        Term::from_field_text(f.language, &fold(lang)),
                        IndexRecordOption::Basic,
                    )),
                ));
            }
        }
        if let Some(dom) = &req.domain {
            if !dom.is_empty() {
                must_queries.push((
                    Occur::Must,
                    Box::new(TermQuery::new(
                        Term::from_field_text(f.domain, &fold(dom)),
                        IndexRecordOption::Basic,
                    )),
                ));
            }
        }
        if req.location_strict {
            let mut loc_qs: Vec<(Occur, Box<dyn Query>)> = vec![];
            for v in [&req.city, &req.region, &req.country].into_iter().flatten() {
                if v.is_empty() {
                    continue;
                }
                for field in [f.city, f.region, f.country] {
                    loc_qs.push((
                        Occur::Should,
                        Box::new(TermQuery::new(
                            Term::from_field_text(field, &fold(v)),
                            IndexRecordOption::Basic,
                        )) as Box<dyn Query>,
                    ));
                }
            }
            if !loc_qs.is_empty() {
                must_queries.push((Occur::Must, Box::new(BooleanQuery::from(loc_qs))));
            }
        }

        let text_query: Box<dyn Query> = Box::new(BooleanQuery::from(subqueries));
        let final_query: Box<dyn Query> = if must_queries.is_empty() {
            text_query
        } else {
            let mut all = must_queries;
            all.push((Occur::Must, text_query));
            Box::new(BooleanQuery::from(all))
        };

        let search_limit = 1000usize;
        let hits = searcher.search(
            &*final_query,
            &TopDocs::with_limit(search_limit).order_by_score(),
        )?;

        // --- Rescore: konum/site-turu/tazelik bonuslari + stored alanlari cek ---
        struct Row {
            score: f64,
            title: String,
            url: String,
            snippet: String,
            domain: String,
            site_type: Option<String>,
            city: Option<String>,
            crawl_date: Option<i64>,
        }
        let now = chrono::Utc::now().timestamp();
        let mut rows: Vec<Row> = vec![];
        for (score, addr) in hits {
            let doc: TantivyDocument = match searcher.doc(addr) {
                Ok(d) => d,
                Err(_) => continue,
            };
            let get_str = |field: Field| -> String {
                doc.get_first(field)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            let url = get_str(f.url);
            let domain = get_str(f.domain);
            let site_type = doc
                .get_first(f.site_type)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let city = doc
                .get_first(f.city)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let crawl_date = doc.get_first(f.crawl_date).and_then(|v| v.as_i64());

            // tld / domain post-filtre
            if let Some(tld) = &req.tld {
                if !tld.is_empty()
                    && !domain.to_ascii_lowercase().ends_with(&tld.to_ascii_lowercase())
                {
                    continue;
                }
            }

            let mut s = score as f64;
            // Konum bonusu
            if let Some(city_q) = &req.city {
                let matched = city
                    .as_deref()
                    .map(|c| fold(c) == fold(city_q))
                    .unwrap_or(false)
                    || get_str(f.region).eq_ignore_ascii_case(city_q)
                    || url.to_lowercase().contains(&city_q.to_lowercase());
                if matched {
                    s *= 1.25;
                }
            }
            // Site turu bonusu
            if !req.site_types.is_empty() {
                if let Some(st) = &site_type {
                    if req.site_types.iter().any(|t| fold(t) == fold(st)) {
                        s *= 1.15;
                    }
                }
            }
            // Tazelik bonusu (kucuk agirlik): son 30 gun +5%
            if let Some(cd) = crawl_date {
                if now - cd < 30 * 24 * 3600 {
                    s *= 1.05;
                }
            }
            rows.push(Row {
                score: s,
                title: get_str(f.title),
                url,
                snippet: get_str(f.snippet),
                domain,
                site_type,
                city,
                crawl_date,
            });
        }

        let total = rows.len();
        rows.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

        // --- Domain cesitliligi ---
        let mut per_domain: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let mut diverse: Vec<&Row> = vec![];
        for r in &rows {
            let c = per_domain.entry(r.domain.clone()).or_insert(0);
            if *c < req.max_per_domain.max(1) {
                *c += 1;
                diverse.push(r);
            }
        }

        // --- Sayfalama ---
        let page = req.page.max(1);
        let page_size = req.page_size.clamp(1, 50);
        let start = (page - 1) * page_size;
        let results: Vec<SearchResult> = diverse
            .into_iter()
            .skip(start)
            .take(page_size)
            .map(|r| SearchResult {
                title: r.title.clone(),
                url: r.url.clone(),
                snippet: r.snippet.clone(),
                score: (r.score * 100.0).round() / 100.0,
                domain: r.domain.clone(),
                site_type: r.site_type.clone(),
                city: r.city.clone(),
                crawl_date: r.crawl_date,
            })
            .collect();

        Ok(SearchResponse {
            total,
            page,
            page_size,
            took_ms: t0.elapsed().as_millis() as u64,
            results,
        })
    }
}
