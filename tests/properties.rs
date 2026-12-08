use hello_rust::{
    db,
    domain::{DisplayName, EmailAddress, MessageBody},
    models::ContactForm,
    repository::{MemoryRepository, MessageRepository, SqliteRepository},
};
use proptest::prelude::*;
use std::sync::{Arc, Mutex};
proptest! {
    #[test]
    fn values_enforce_unicode_lengths(count in 0usize..2100) {
        let raw = format!("  {}  ", "🦀".repeat(count));
        let name = DisplayName::try_from(raw.clone());
        let body = MessageBody::try_from(raw);
        prop_assert_eq!(name.is_ok(), (1..=100).contains(&count));
        prop_assert_eq!(body.is_ok(), (1..=2000).contains(&count));
        if let Ok(body) = body { prop_assert_eq!(body.as_str().chars().count(), count); }
    }

    #[test]
    fn email_preserves_valid_address_and_rejects_second_at(local in "[a-z0-9]{1,40}", domain in "[a-z]{1,40}") {
        let address = format!("{local}@{domain}.example");
        let parsed = EmailAddress::try_from(format!(" {address} ")).unwrap();
        prop_assert_eq!(parsed.as_str(), address);
        let invalid = format!("{local}@@{domain}.example");
        prop_assert!(EmailAddress::try_from(invalid).is_err());
    }

    #[test]
    fn paging_walks_every_row_once(count in 0usize..80, limit in 1usize..25) {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        db::migrate(&mut connection).unwrap();
        let sqlite = SqliteRepository(Arc::new(Mutex::new(connection)));
        let memory = MemoryRepository::default();
        let message = ContactForm {name:"Ada".into(),email:"ada@example.com".into(),message:"Hello".into()}.validate().unwrap();
        for repo in [&sqlite as &dyn MessageRepository,&memory] {
            for time in 0..count {repo.insert(message.clone(), time as i64).unwrap();}
            let mut cursor = None;
            let mut ids = Vec::new();
            for _ in 0..=count {
                let page = repo.list(limit, cursor).unwrap();
                prop_assert!(page.items.len() <= limit);
                ids.extend(page.items.into_iter().map(|row| row.id));
                cursor = page.next_cursor;
                if cursor.is_none() { break; }
                prop_assert_eq!(cursor, ids.last().copied());
            }
            prop_assert_eq!(ids,(1..=count as i64).rev().collect::<Vec<_>>());
        }
    }
}

#[test]
fn validation_accepts_exact_limits_and_rejects_malformed_addresses() {
    for (count, expected) in [(99, true), (100, true), (101, false)] {
        assert_eq!(DisplayName::try_from("🦀".repeat(count)).is_ok(), expected);
    }
    for (count, expected) in [(1999, true), (2000, true), (2001, false)] {
        assert_eq!(MessageBody::try_from("🦀".repeat(count)).is_ok(), expected);
    }
    assert!(DisplayName::try_from(" ".to_owned()).is_err());
    assert!(MessageBody::try_from(" ".to_owned()).is_err());
    for address in [
        "@example.com",
        ".ada@example.com",
        "ada.@example.com",
        "a..da@example.com",
        "áda@example.com",
        "a da@example.com",
        "ada@example",
        "ada@.com",
        "ada@-example.com",
        "ada@example-.com",
        "ada@exam_ple.com",
    ] {
        assert!(
            EmailAddress::try_from(address.to_owned()).is_err(),
            "{address}"
        );
    }
    assert!(EmailAddress::try_from("ada.smith+test@example-mail.com".to_owned()).is_ok());
    let long = format!("{}@example.com", "a".repeat(242));
    assert_eq!(long.len(), 254);
    assert!(EmailAddress::try_from(long.clone()).is_ok());
    assert!(EmailAddress::try_from(format!("a{long}")).is_err());
}
