use super::*;

use super::*;

fn titles(section: Section, filter: &Filter) -> Vec<String> {
    let (_, rows) = section.visible(filter);
    rows.into_iter()
        .map(|(row, _)| row.title.shown.into_owned())
        .collect()
}

fn window(locale: Locale) -> Section {
    let mut window = Section::new(translated(locale, "Notifications"));
    window.toggle("Check for updates", "Ask GitHub once a day.", |settings| {
        &mut settings.check_for_updates
    });
    let (title, description) = sound_text(locale, false);
    window.row(title, description, |_, _| {});
    window.toggle(
        translated(locale, "Play sounds for group messages"),
        "",
        |settings| &mut settings.group_sounds,
    );
    window
}

#[test]
fn an_empty_search_shows_every_row() {
    let filter = Filter::new("  ");
    assert!(filter.is_empty());
    assert_eq!(window(Locale::English).visible(&filter).1.len(), 3);
}

#[test]
fn the_search_matches_titles_and_descriptions_ignoring_case_and_accents() {
    let rows = |query| titles(window(Locale::English), &Filter::new(query));
    assert_eq!(
        rows("SOUND"),
        ["Message sound", "Play sounds for group messages"]
    );
    assert_eq!(rows("github"), ["Check for updates"]);
    assert!(rows("proxy").is_empty(), "an empty section is left out");
    // German folds its umlauts, so "tone" finds "Töne".
    let german = |query| titles(window(Locale::German), &Filter::new(query));
    assert_eq!(german("tone"), ["Töne für Gruppennachrichten abspielen"]);
}

#[test]
fn a_translated_setting_is_found_in_english_too() {
    let german = |query| titles(window(Locale::German), &Filter::new(query));
    assert_eq!(german("Nachrichtenton"), ["Nachrichtenton"]);
    assert_eq!(german("message sound"), ["Nachrichtenton"]);
}

#[test]
fn a_matching_section_title_keeps_all_its_rows() {
    let rows = titles(window(Locale::German), &Filter::new("notifications"));
    assert_eq!(rows.len(), 3);
    let rows = titles(window(Locale::German), &Filter::new("benachrichtigungen"));
    assert_eq!(rows.len(), 3);
    let rows = titles(window(Locale::Turkish), &Filter::new("bildirimler"));
    assert_eq!(rows.len(), 3);
}

#[test]
fn blocks_are_found_by_their_keywords() {
    let mut account = Section::new(translated(Locale::English, "Account"));
    account.block(
        vec![translated(Locale::English, "Unlink this computer")],
        |_, _| {},
    );
    assert_eq!(account.visible(&Filter::new("unlink")).1.len(), 1);
    let mut account = Section::new(translated(Locale::English, "Account"));
    account.block(Vec::new(), |_, _| {});
    assert!(account.visible(&Filter::new("unlink")).1.is_empty());
}
