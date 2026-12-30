//! Signs that a task touches stored data: a migration, or data and tables that
//! are changed or deleted. The model tells what can be undone, and has been wrong
//! about that: these are words and patterns, which ask once too often rather than
//! once too rarely. Pure.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::result::Solution;
use crate::review::hunk_header;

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
const STATEMENTS: [[&str; 2]; 9] = [
    ["alter", "table"],
    ["drop", "table"],
    ["drop", "column"],
    ["drop", "index"],
    ["drop", "schema"],
    ["drop", "database"],
    ["delete", "from"],
    ["create", "table"],
    ["truncate", "table"],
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
const DATA_WORDS: [&str; 6] = ["data", "данные", "данных", "данным", "данными", "бд"];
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
    texts.extend(solution.parts.iter().map(|p| &p.does));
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
fn statement(small: &[impl AsRef<str>]) -> Option<usize> {
    small.windows(2).position(|pair| {
        let pair = [pair[0].as_ref(), pair[1].as_ref()];
        STATEMENTS.contains(&pair)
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

/// A file of the code that changes stored data, and what tells so.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Touched {
    pub repo: String,
    pub file: String,
    pub sign: String,
}

/// The folders of migrations, and other files that are about stored data alone.
const MIGRATIONS: [&str; 6] = [
    "migrations",
    "migration",
    "migrate",
    "alembic",
    "flyway",
    "liquibase",
];
const SCHEMAS: [&str; 2] = ["schema.prisma", "schema.rb"];
/// Where code does not run in production.
const APART_FOLDERS: [&str; 6] = [
    "test",
    "tests",
    "testdata",
    "__tests__",
    "vendor",
    "node_modules",
];
const APART_NAMES: [&str; 3] = ["_test.", ".test.", ".spec."];
/// Calls of ORMs and of tools for migrations, in small letters. Those that delete
/// are told from the calls of maps and of HTTP clients by their arguments.
const CALLS: [&str; 24] = [
    "automigrate(",
    "createtable",
    "create_table",
    "droptable",
    "drop_table",
    "renametable",
    "rename_table",
    "addcolumn",
    "add_column",
    "dropcolumn",
    "removecolumn",
    "remove_column",
    "renamecolumn",
    "rename_column",
    "altercolumn",
    "alter_column",
    "op.drop_",
    "op.execute(",
    "deletemany",
    "delete_all",
    "destroy_all",
    ".delete()",
    ".delete({",
    "session.delete(",
];
/// Of GORM: a pointer to the model, which no map takes.
const DELETES: &str = ".Delete(&";
/// As much of a line as is shown.
const SHOWN: usize = 80;

/// The files of `review::patch_since` that change stored data.
pub fn in_diff(repo: &str, patch: &str) -> Vec<Touched> {
    let mut found: Vec<Touched> = Vec::new();
    // The file, if its lines are to be looked at.
    let mut file: Option<String> = None;
    // Only so many lines are the hunk's own, whatever they look like.
    let mut left = 0;
    let mut touch = |file: String, sign: String| {
        let repo = repo.to_string();
        found.push(Touched { repo, file, sign });
    };
    for line in patch.split_terminator('\n') {
        if left > 0 && !line.starts_with('\\') {
            left -= 1;
            if line.starts_with(['+', '-'])
                && let Some(sign) = of_line(&line[1..])
                && let Some(file) = file.take()
            {
                touch(file, sign);
            }
        } else if let Some(((_, old), (_, new))) = hunk_header(line) {
            left = old + new;
        } else if let Some(names) = line.strip_prefix("diff --git ") {
            let name = same_name(names);
            match of_path(&name) {
                Some(sign) => {
                    touch(name, sign.into());
                    file = None;
                }
                None => file = (!is_apart(&name)).then_some(name),
            }
        }
    }
    found
}

/// Of `a/<name> b/<name>`: without renames both are the same.
fn same_name(names: &str) -> String {
    let half = names.len().saturating_sub(1) / 2;
    let first = names.get(..half).unwrap_or(names);
    let first = first
        .strip_prefix('"')
        .map_or(first, |quoted| quoted.strip_suffix('"').unwrap_or(quoted));
    first.strip_prefix("a/").unwrap_or(first).to_string()
}

fn of_path(path: &str) -> Option<&'static str> {
    let path = path.to_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let is_migration = folders.split('/').any(|f| MIGRATIONS.contains(&f))
        || format!("/{folders}/").contains("/db/changelog/");
    if is_migration || is_versioned(name) {
        return Some("a migration");
    }
    if is_apart(&path) {
        return None;
    }
    let is_schema = name.ends_with(".sql") || SCHEMAS.contains(&name);
    is_schema.then_some("SQL or a schema")
}

/// "v12__visits.java"
fn is_versioned(name: &str) -> bool {
    let version = name.strip_prefix('v').and_then(|v| v.split_once("__"));
    version.is_some_and(|(v, _)| {
        v.starts_with(|c: char| c.is_ascii_digit())
            && v.chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | '_'))
    })
}

fn is_apart(path: &str) -> bool {
    let path = path.to_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    folders.split('/').any(|f| APART_FOLDERS.contains(&f))
        || APART_NAMES.iter().any(|n| name.contains(n))
        || name.ends_with(".md")
}

/// SQL told by one word: "UPDATE visits", whose rest is in the next line, but not
/// "FOR UPDATE NOWAIT", and "TRUNCATE visits".
fn is_shouted(line: &str) -> bool {
    let words = words(line);
    let mut pairs = words.windows(2).enumerate();
    pairs.any(|(i, pair)| {
        let locks = i > 0 && words[i - 1].eq_ignore_ascii_case("for");
        pair[0] == "TRUNCATE" || pair[0] == "UPDATE" && !locks
    })
}

/// The line, when it changes stored data or its form.
fn of_line(line: &str) -> Option<String> {
    let lower = line.to_lowercase();
    let in_words = || {
        let small = words(&lower);
        let mut from = small.iter().skip_while(|w| **w != "update").skip(1);
        statement(&small).is_some() || from.any(|w| *w == "set") || is_shouted(line)
    };
    let is_sign =
        CALLS.iter().any(|call| lower.contains(call)) || line.contains(DELETES) || in_words();
    is_sign.then(|| {
        let line = line.trim();
        let mut shown: String = line.chars().take(SHOWN).collect();
        if shown.len() < line.len() {
            shown.push('…');
        }
        shown
    })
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
            parts: Vec::new(),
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
            "Delete the expired data of the users nightly",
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

    /// A changed file whose hunk holds `lines`, all of them changed.
    fn patch(file: &str, lines: &[&str]) -> String {
        let (old, new): (Vec<&&str>, Vec<&&str>) = lines.iter().partition(|l| l.starts_with('-'));
        format!(
            "diff --git a/{file} b/{file}\nindex 1..2 100644\n--- a/{file}\n+++ b/{file}\n@@ -1,{} +1,{} @@ fn drop table x\n{}\n",
            old.len(),
            new.len(),
            lines.join("\n")
        )
    }

    fn signs(patch: &str) -> Vec<(String, String)> {
        let all = in_diff("api", patch).into_iter();
        all.map(|t| {
            assert_eq!(t.repo, "api");
            (t.file, t.sign)
        })
        .collect()
    }

    fn sign(file: &str, line: &str) -> Option<String> {
        signs(&patch(file, &[line])).pop().map(|(_, sign)| sign)
    }

    #[test]
    fn signs_in_paths_and_lines() {
        for file in [
            "db/migrations/0001_visits.go",
            "app/Migration/x.php",
            "migrate/a.py",
            "alembic/versions/1.py",
            "src/flyway/a.txt",
            "liquibase/a.xml",
            "db/changelog/1.yaml",
            "java/V12__Visits.java",
            "sql/seed.sql",
            "prisma/schema.prisma",
            "db/schema.rb",
            "db/structure.sql",
        ] {
            assert!(sign(file, "+x").is_some(), "{file}");
        }
        for line in [
            "+ALTER TABLE visits ADD at",
            "-    drop column at,",
            "+q := `delete from visits`",
            "+CREATE TABLE IF NOT EXISTS visits (",
            "+UPDATE visits SET at = 1",
            "+TRUNCATE TABLE visits",
            "+db.Exec(`TRUNCATE visits CASCADE`)",
            "+db.AutoMigrate(&Visit{})",
            "+m.DropColumn(&Visit{}, \"at\")",
            "+m.DropTable(\"visits\")",
            "+m.RenameColumn(\"a\", \"b\")",
            "+    op.drop_column('visits', 'at')",
            "+    op.alter_column('visits', 'at')",
        ] {
            assert_eq!(
                sign("a.go", line).as_deref(),
                Some(line[1..].trim()),
                "{line}"
            );
        }
        for line in [
            "+slug.truncate(60)",
            "+x := table.Update()",
            "+// the set of rows",
            "-return nil",
        ] {
            assert_eq!(sign("a.go", line), None, "{line}");
        }
    }

    #[test]
    fn one_for_each_file() {
        let one = patch("a b.go", &["-DROP TABLE a", "+DROP TABLE b"]);
        let two = patch("web/формы.go", &["+DROP TABLE c"]);
        let none = patch("c.go", &["+x"]);
        let files = |p: &str| signs(p).into_iter().map(|s| s.0).collect::<Vec<_>>();
        assert_eq!(
            files(&[one, none, two].concat()),
            ["a b.go", "web/формы.go"]
        );
    }

    #[test]
    fn tests_and_docs_do_not_count() {
        for file in [
            "store/visits_test.go",
            "src/a.test.ts",
            "src/a.spec.ts",
            "test/a.py",
            "app/tests/seed.sql",
            "testdata/seed.sql",
            "src/__tests__/a.ts",
            "vendor/x/a.go",
            "node_modules/x/a.js",
            "docs/how.md",
        ] {
            assert_eq!(sign(file, "+DROP TABLE a"), None, "{file}");
        }
    }

    #[test]
    fn a_test_folder_does_not_hide_a_migration() {
        assert!(sign("tests/migrations/1.sql", "+x").is_some());
    }

    #[test]
    fn a_removed_file_counts() {
        let file = "db/migrations/1.sql";
        let patch = format!(
            "diff --git a/{file} b/{file}\ndeleted file mode 100644\nindex 1..0\n--- a/{file}\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n"
        );
        assert_eq!(signs(&patch)[0].0, file);
        // Without a line of its own, as an empty one or one whose mode changed.
        let patch = format!("diff --git a/{file} b/{file}\nold mode 1\nnew mode 2\n");
        assert_eq!(signs(&patch)[0].0, file);
    }

    #[test]
    fn a_line_that_looks_like_a_header_is_a_line() {
        let lines = [
            "--- drop table a",
            "-diff --git a/x.sql b/x.sql",
            "+++ b/y.sql",
            "+@@ -1 +1 @@",
            "+DROP TABLE b",
        ];
        let sign = ("a.go".to_string(), "-- drop table a".to_string());
        assert_eq!(signs(&patch("a.go", &lines)), [sign]);
        // The text beside the numbers of a hunk is not changed.
        assert_eq!(signs(&patch("a.go", &["+x"])), []);
    }

    #[test]
    fn binary_files_do_not_break_it() {
        let binary = "diff --git a/a.png b/a.png\nindex 1..2 100644\nBinary files a/a.png and b/a.png differ\n";
        let next = patch("b.go", &["+DROP TABLE a", "\\ No newline at end of file"]);
        assert_eq!(signs(&[binary, &next].concat()).len(), 1);
        // Git quotes a name with such characters.
        let odd = "diff --git \"a/db/migrations/a\\tb\" \"b/db/migrations/a\\tb\"\nold mode 1\n";
        assert_eq!(signs(odd)[0].0, "db/migrations/a\\tb");
        let long = format!("+DROP TABLE {}", "ы".repeat(500));
        assert!(sign("a.go", &long).unwrap().chars().count() <= 100);
    }

    #[test]
    fn calls_of_orms_count() {
        for line in [
            "+db.Where(\"at < ?\", t).Delete(&Visit{})",
            "+Visit.objects.filter(old=True).delete()",
            "+await prisma.visit.deleteMany({})",
            "+await prisma.visit.delete({ where: { id } })",
            "+    session.delete(visit)",
            "+Visit.where(old: true).destroy_all",
            "+Visit.delete_all",
            "+await knex.schema.dropTable('visits')",
            "+queryInterface.removeColumn('visits', 'at')",
            "+m.CreateTable(&Visit{})",
            "+op.add_column('visits', x)",
            "+op.execute(x)",
            "+remove_column :visits, :at",
            // It goes on in the next line.
            "+_, err := db.Exec(`UPDATE visits",
        ] {
            assert!(sign("a.go", line).is_some(), "{line}");
        }
        for line in [
            "+delete(seen, key)",
            "+seen.delete(key);",
            "+headers.delete('x')",
            "+SELECT id FROM visits FOR UPDATE SKIP LOCKED",
            "+// update the visits",
        ] {
            assert_eq!(sign("a.go", line), None, "{line}");
        }
    }
}
