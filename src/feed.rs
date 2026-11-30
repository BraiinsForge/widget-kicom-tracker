use crate::model::finished;
use bmc_wasm_sdk::{JsonDoc, JsonKind, parse_datetime};

#[derive(Clone)]
pub(crate) struct Person {
    pub(crate) name: String,
    pub(crate) position: String,
    pub(crate) avatar: String,
}

#[derive(Clone)]
pub(crate) struct Bet {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) status: String,
    pub(crate) deadline: String,
    pub(crate) subject: String,
    pub(crate) people: Vec<Person>,
    pub(crate) stake: String,
    pub(crate) outcome: String,
    pub(crate) metrics: Vec<String>,
    pub(crate) closed: Option<i64>,
}

// Each bet and each byte of text read costs fuel, and on 26.11
// a callback that runs out ends the widget for good.
// With the body cap in `source`, the costliest feed accepted takes under half a callback.
pub(crate) const MAX_BETS: usize = 48;
// The widest layout draws four opponents, so reading more only costs fuel.
pub(crate) const MAX_OPPONENTS: usize = 4;
// A stamp is saved in a file named after the id in hex, and a file name holds 255 bytes.
pub(crate) const MAX_ID_BYTES: usize = 100;

pub(crate) fn date(value: &str) -> Option<i64> {
    parse_datetime(value).or_else(|| parse_datetime(&[value, "T00:00:00Z"].concat()))
}

/// Reads the fields under one JSON pointer through a single path buffer:
/// a `format!` per field cost more fuel than the reads themselves.
struct Fields<'a> {
    doc: &'a JsonDoc,
    path: String,
    prefix: usize,
}

impl<'a> Fields<'a> {
    fn at(doc: &'a JsonDoc, prefix: String) -> Self {
        Self {
            doc,
            prefix: prefix.len(),
            path: prefix,
        }
    }

    fn path(&mut self, field: &str) -> &str {
        self.path.truncate(self.prefix);
        self.path.push('/');
        self.path.push_str(field);
        &self.path
    }

    fn str(&mut self, field: &str) -> Option<String> {
        let doc = self.doc;
        doc.str(self.path(field))
    }

    /// An optional field, empty when the feed leaves it out.
    fn text(&mut self, field: &str) -> String {
        self.str(field).unwrap_or_default()
    }

    fn kind(&mut self, field: &str) -> Option<JsonKind> {
        let doc = self.doc;
        doc.kind(self.path(field))
    }

    fn len(&mut self, field: &str) -> Option<usize> {
        let doc = self.doc;
        doc.len(self.path(field))
    }
}

pub(crate) fn parse(body: &[u8]) -> Option<(Vec<Bet>, String)> {
    let doc = JsonDoc::parse(body);
    if doc.f64("/data/schema_version") != Some(1.0) {
        return None;
    }
    let generated = doc.str("/data/generated_at")?;
    date(&generated)?;
    let count = doc.len("/data/wagers")?;
    if doc.kind("/data/wagers") != Some(JsonKind::Array) || count > MAX_BETS || count == 0 {
        return None;
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut bets = Vec::with_capacity(count);
    for i in 0..count {
        let mut bet = Fields::at(&doc, format!("/data/wagers/{i}"));
        let id = bet.str("id")?;
        if id.is_empty() || id.len() > MAX_ID_BYTES || !ids.insert(id.clone()) {
            return None;
        }
        let deadline = bet.str("deadline")?;
        date(&deadline)?;
        let closed = match bet.kind("closed_at") {
            None | Some(JsonKind::Null) => None,
            _ => Some(date(&bet.str("closed_at")?)?),
        };
        let mut metrics = Vec::new();
        let value = bet.text("metric/value");
        if !value.is_empty() {
            metrics.push(format!(
                "{}: {} · {}",
                bet.text("metric/label"),
                value,
                bet.text("metric/detail")
            ));
        }
        let mut people = vec![Person {
            name: bet.str("kicom/name").unwrap_or_else(|| "Kicom".into()),
            position: bet.text("kicom/position"),
            avatar: bet.text("kicom/avatar"),
        }];
        let others = bet.len("counterparties").unwrap_or(0).min(MAX_OPPONENTS);
        let list = bet.path("counterparties").to_owned();
        for j in 0..others {
            let mut person = Fields::at(&doc, format!("{list}/{j}"));
            people.push(Person {
                name: person.text("name"),
                position: person.text("position"),
                avatar: person.text("avatar"),
            });
        }
        bets.push(Bet {
            id,
            title: bet.str("title")?,
            status: bet.str("status")?,
            deadline,
            subject: bet.str("claim")?,
            people,
            stake: bet.text("stake"),
            outcome: bet.str("outcome_note")?,
            metrics,
            closed,
        });
    }
    bets.sort_by(|a, b| {
        finished(&a.status)
            .cmp(&finished(&b.status))
            .then(a.deadline.cmp(&b.deadline))
            .then(a.id.cmp(&b.id))
    });
    Some((bets, generated))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{avatar_url, visible};
    use bmc_wasm_sdk::wasm_test;

    const FEED: &str = include_str!("../tests/fixtures/wagers-v1.json");

    #[wasm_test]
    fn partner_feed_preserves_content_participants_and_retention() {
        let (bets, generated) = parse(FEED.as_bytes()).unwrap();
        assert_eq!(bets.len(), 13);
        assert_eq!(generated, "2026-11-22T09:04:32Z");
        let coin = bets.iter().find(|b| b.id == "vzorkoin-cena-2026").unwrap();
        assert_eq!(coin.title, "Vzorkoin nad 2 000 Kč");
        assert_eq!(coin.deadline, "2026-12-31");
        assert!(coin.subject.starts_with("Fiktivní token Vzorkoin"));
        assert!(coin.outcome.starts_with("Rozhoduje závěrečný kurz"));
        assert_eq!(coin.stake, "10 000 Kč na charitativní účely");
        assert!(coin.metrics[0].contains("1 412 Kč"));
        assert_eq!(coin.people[0].position, "NE");
        assert!(avatar_url(&coin.people[0].avatar).is_some());
        let multi = bets.iter().find(|b| b.id == "drony-100-2026").unwrap();
        assert_eq!(multi.people.len(), 3);
        assert_eq!(multi.people[2].name, "Klára Pokusná");
        assert_eq!(multi.closed, date("2026-10-27"));
        let now = date("2026-11-23").unwrap();
        assert_eq!(
            bets.iter()
                .filter(|b| visible(&b.status, b.closed, now, 3))
                .count(),
            6
        );
    }

    #[wasm_test]
    fn nullable_fields_and_review_remain_supported() {
        let input = FEED
            .replace("\"status\": \"open\"", "\"status\": \"review\"")
            .replace("\"position\": \"NE\"", "\"position\": null")
            .replace(
                "\"avatar\": \"/api/v1/data/kicomtracker/avatar/kicom-jpg.jpg\"",
                "\"avatar\": null",
            )
            .replace("\"stake\": \"Nedoloženo\"", "\"stake\": null");
        let (bets, _) = parse(input.as_bytes()).unwrap();
        let review = bets.iter().find(|b| b.status == "review").unwrap();
        assert!(visible(&review.status, review.closed, i64::MAX, 0));
        assert!(review.people[0].avatar.is_empty());
        assert!(review.people[0].position.is_empty());
        let draw = bets.iter().find(|b| b.id == "kolo-dodavky-2023").unwrap();
        assert!(draw.stake.is_empty());
        assert!(draw.metrics.is_empty());
    }

    #[wasm_test]
    fn incompatible_or_malformed_snapshots_do_not_replace_cache() {
        for input in [
            FEED.replace("\"schema_version\": 1", "\"schema_version\": 2"),
            FEED.replace("\"schema_version\": 1", "\"schema_version\": null"),
            FEED.replace("\"schema_version\": 1", "\"schema_version\": \"1\""),
            FEED.replace("\"outcome_note\":", "\"outcomeNote\":"),
            FEED.replace(
                "\"closed_at\": \"2024-11-13\"",
                "\"closed_at\": \"invalid\"",
            ),
            FEED.replace(
                "\"id\": \"vzorkoin-top10\"",
                "\"id\": \"vzorkoin-cena-2026\"",
            ),
            FEED.replace("\"data\": {", "\"feed\": {"),
        ] {
            assert!(parse(input.as_bytes()).is_none());
        }
    }

    /// `count` bets in the feed's order: the finished ones first, the open one last.
    fn feed_of(count: usize) -> String {
        let bets: Vec<String> = (0..count)
            .map(|i| {
                let status = if i + 1 == count { "open" } else { "won" };
                format!(
                    r#"{{"id": "bet-{i}", "title": "t", "status": "{status}", "claim": "c",
                        "outcome_note": "", "deadline": "2027-12-31"}}"#
                )
            })
            .collect();
        format!(
            r#"{{"data": {{"schema_version": 1, "generated_at": "2026-01-01T00:00:00Z",
                "wagers": [{}]}}}}"#,
            bets.join(", ")
        )
    }

    #[wasm_test]
    fn a_feed_over_the_cap_is_refused_whole() {
        assert_eq!(
            parse(feed_of(MAX_BETS).as_bytes()).map(|(bets, _)| bets.len()),
            Some(MAX_BETS)
        );
        assert!(
            parse(feed_of(MAX_BETS + 1).as_bytes()).is_none(),
            "the open bets come last, so reading part of a feed would drop them"
        );
    }
}
