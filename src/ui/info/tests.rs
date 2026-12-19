use super::*;

/// The picture opens the viewer on its own, not a chat's album (#640).
#[test]
fn a_profile_picture_opens_alone_in_the_viewer() {
    let path = std::path::Path::new("/fixture/1_s_whatsapp_net-full.jpg");
    assert!(crate::image_preview::can_view(path));
    let crate::model::Action::PreviewImage {
        path: shown,
        chat,
        message,
        card,
    } = super::view_photo(path)
    else {
        panic!("the viewer");
    };
    assert_eq!(shown, path);
    assert!(chat.is_empty() && message.is_empty() && card.is_none());
}

use super::domain;

#[test]
fn a_links_site_drops_the_scheme_the_www_and_the_path() {
    assert_eq!(domain("https://spotifast.rocks/"), "spotifast.rocks");
    assert_eq!(
        domain("https://www.rust-lang.org/learn?x=1"),
        "rust-lang.org"
    );
    assert_eq!(domain("engine.rocks#top"), "engine.rocks");
}

#[test]
fn a_links_site_is_the_host_the_browser_opens_not_its_userinfo() {
    assert_eq!(
        domain("https://bank.example@attacker.example/path"),
        "attacker.example"
    );
    assert_eq!(
        domain("https://user:pass@www.attacker.example:8080/"),
        "attacker.example"
    );
}

#[test]
fn groups_in_common_are_the_groups_we_still_share_by_name() {
    use crate::model::Chat;
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _events) = crate::app::App::headless(
        crate::paths::AppDirs::under(directory.path()),
        crate::settings::Settings::default(),
    );
    let me = "15550001111@s.whatsapp.net";
    app.me = Some(me.to_owned());
    let ada = "1@s.whatsapp.net";
    let group = |id: &str, name: &str, members: &[&str]| {
        let mut chat = Chat::new(id.into(), name.into());
        chat.group_subject_known = true;
        chat.participants = members.iter().map(|member| (*member).to_owned()).collect();
        chat
    };
    let mut left = group("3@g.us", "Left", &[ada, me]);
    left.left = true;
    let mut locked = group("4@g.us", "Locked", &[ada, me]);
    locked.locked = true;
    app.chats = vec![
        group("1@g.us", "Zeta", &[ada, "2@s.whatsapp.net", me]),
        group("2@g.us", "alpha", &[ada, me]),
        group("5@g.us", "Without Ada", &["2@s.whatsapp.net", me]),
        // A member list without us: Ada is still in it, we are not.
        group("6@g.us", "Removed", &[ada]),
        left,
        locked,
        Chat::new(ada.into(), "Ada".into()),
    ];
    let names: Vec<String> = super::groups_in_common(&app, ada)
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    assert_eq!(names, ["alpha", "Zeta"]);
    assert!(super::groups_in_common(&app, "9@s.whatsapp.net").is_empty());
}
