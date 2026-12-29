//! Signs that a task touches stored data: a migration, or data and tables that
//! are changed or deleted. The model tells what can be undone, and has been wrong
//! about that: these are words and patterns, which ask once too often rather than
//! once too rarely. Pure.

use super::result::Solution;

/// As many as the user is told.
const TOLD: usize = 5;

/// How words begin that are enough alone.
const ALONE: [&str; 11] = [
    "migrat",
    "миграц",
    "мигрир",
    "truncat",
    "backfill",
    "бэкфил",
    "flyway",
    "liquibase",
    "alembic",
    "goose",
    "ddl",
];
/// Statements of SQL, word by word.
const STATEMENTS: [&[&str]; 9] = [
    &["alter", "table"],
    &["drop", "table"],
    &["drop", "column"],
    &["drop", "index"],
    &["drop", "schema"],
    &["drop", "database"],
    &["delete", "from"],
    &["create", "table"],
    &["truncate", "table"],
];
/// How words begin that change something, and those that name stored data.
const CHANGES: [&str; 36] = [
    "delet",
    "remov",
    "drop",
    "purg",
    "wipe",
    "wiping",
    "eras",
    "prun",
    "clean",
    "archiv",
    "renam",
    "mov",
    "convert",
    "rewrit",
    "updat",
    "chang",
    "alter",
    "удал",
    "очищ",
    "очист",
    "стер",
    "стир",
    "перен",
    "перемещ",
    "переимен",
    "преобраз",
    "конверт",
    "перепис",
    "обнов",
    "измен",
    "меня",
    "архив",
    "чист",
    "сброс",
    "обнул",
    "замен",
];
const DATA: [&str; 10] = [
    "table",
    "column",
    "row",
    "record",
    "database",
    "таблиц",
    "колон",
    "столб",
    "запис",
    "хранилищ",
];
/// Whole words: "данный" is no data.
const DATA_WORDS: [&str; 5] = ["данные", "данных", "данным", "данными", "бд"];
/// A new one is a migration as well.
const ADDS: [&str; 4] = ["add", "добав", "созда", "нов"];
const COLUMN: [&str; 3] = ["column", "колон", "столб"];
/// So many words may stand between the change and the data.
const APART: usize = 6;

/// What of the solution tells of it, as written there.
pub fn in_solution(solution: &Solution) -> Vec<String> {
    let mut texts = vec![&solution.text];
    texts.extend(solution.repos.iter().map(|r| &r.why));
    texts.extend(&solution.questions);
    for d in solution.decisions.iter().flatten() {
        texts.push(&d.question);
        texts.extend(&d.options);
        texts.push(&d.why);
    }
    let mut found: Vec<String> = Vec::new();
    for sign in texts.into_iter().flat_map(|text| in_text(text)) {
        if !found
            .iter()
            .any(|f| f.to_lowercase() == sign.to_lowercase())
        {
            found.push(sign);
        }
    }
    found.truncate(TOLD);
    found
}

fn in_text(text: &str) -> Vec<String> {
    sentences(text).flat_map(in_sentence).collect()
}

/// A dot ends one only before a space: names of files hold dots too.
fn sentences(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', ';', '!', '?'])
        .flat_map(|line| line.split(". "))
}

fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

fn begins(word: &str, with: &[&str]) -> bool {
    with.iter().any(|w| word.starts_with(w))
}

fn in_sentence(sentence: &str) -> Vec<String> {
    let written = words(sentence);
    let small: Vec<String> = written.iter().map(|w| w.to_lowercase()).collect();
    let mut found = Vec::new();
    for (i, word) in small.iter().enumerate() {
        if begins(word, &ALONE) {
            found.push(written[i].to_string());
        }
    }
    if let Some(at) = statement(&small) {
        found.push(written[at..at + 2].join(" "));
    } else if let Some((change, data)) = change_of_data(&small) {
        found.push(format!("{} … {}", written[change], written[data]));
    }
    found
}

/// Where a statement of SQL begins.
fn statement(small: &[String]) -> Option<usize> {
    (0..small.len()).find(|&at| {
        let is = |s: &&[&str]| s.iter().zip(&small[at..]).filter(|(a, b)| a == b).count() == 2;
        STATEMENTS.iter().any(is)
    })
}

/// A change and the data it is about, in either order.
fn change_of_data(small: &[String]) -> Option<(usize, usize)> {
    let is_data = |w: &str| begins(w, &DATA) || DATA_WORDS.contains(&w);
    let pairs = small.iter().enumerate().flat_map(|(i, word)| {
        let near = i.saturating_sub(APART)..(i + APART + 1).min(small.len());
        near.filter(move |&j| j != i).map(move |j| (i, j, word))
    });
    let mut signs = pairs.filter(|&(_, j, word)| {
        begins(word, &CHANGES) && is_data(&small[j])
            || begins(word, &ADDS) && begins(&small[j], &COLUMN)
    });
    signs.next().map(|(i, j, _)| (i, j))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::result::{Decision, WantedRepo};

    fn solution(text: &str) -> Solution {
        Solution {
            text: text.into(),
            repos: vec![WantedRepo {
                name: "api".into(),
                why: String::new(),
            }],
            questions: Vec::new(),
            decisions: Some(vec![Decision {
                id: 1,
                question: "Where?".into(),
                options: vec!["Here".into(), "There".into()],
                recommended: Some(1),
                reversible: true,
                in_scope: true,
                why: String::new(),
            }]),
        }
    }

    fn found(text: &str) -> Vec<String> {
        in_solution(&solution(text))
    }

    #[test]
    fn a_migration_is_found_in_either_language() {
        for text in [
            "A migration adds the column",
            "Migrate the old values first",
            "Добавить миграцию",
            "`ALTER TABLE visits` by hand",
            "drop table visits",
            "Backfill the empty ones",
            "Удалить старые записи из таблицы",
            "Очищаем устаревшие данные раз в сутки",
            "Переименовать колонку `at`",
            "Rename the column `at`",
            "Rows older than a year are deleted",
            "Move the stored data to another table",
            "Update all records to the new status",
            "Add a column for the limit",
        ] {
            assert!(!found(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn it_is_told_as_it_was_written() {
        assert_eq!(found("A Migration, and one more migration"), ["Migration"]);
        assert_eq!(found("Rename the column `at`"), ["Rename … column"]);
        assert_eq!(found("ALTER TABLE visits"), ["ALTER TABLE"]);
        let many = "migration backfill truncate flyway goose alembic liquibase";
        assert_eq!(found(many).len(), 5);
    }

    #[test]
    fn it_is_found_wherever_it_stands() {
        let word = || "a migration".to_string();
        let places: [fn(&mut Solution, String); 5] = [
            |s, w| s.repos[0].why = w,
            |s, w| s.questions = vec![w],
            |s, w| s.decisions.as_mut().unwrap()[0].question = w,
            |s, w| s.decisions.as_mut().unwrap()[0].options[1] = w,
            |s, w| s.decisions.as_mut().unwrap()[0].why = w,
        ];
        for put in places {
            let mut solution = solution("Do X");
            assert!(in_solution(&solution).is_empty());
            put(&mut solution, word());
            assert_eq!(in_solution(&solution), ["migration"]);
        }
    }

    #[test]
    fn saying_there_is_none_counts() {
        assert!(!found("No migration is needed").is_empty());
        assert!(!found("Миграций нет").is_empty());
    }

    #[test]
    fn other_changes_are_not_found() {
        for text in [
            "Remove the unused import",
            "Return 400 for an empty name",
            "Удалить неиспользуемую функцию",
            "Удалить данный параметр",
            "Move the check into the handler",
            // Not in one sentence, and too far apart.
            "Remove the flag. The table stays as it is",
            "Remove the flag\n- the table stays",
            "Remove the flag that nobody has used for years in any of the known table",
        ] {
            assert_eq!(found(text), Vec::<String>::new(), "{text}");
        }
    }
}
