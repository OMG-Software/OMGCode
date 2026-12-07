//! A `github` host that holds a GitHub sign-in (ADR-0148), against the real
//! control journal and the real native credential store.

use omgcode_platform::credentials::Zeroizing;

use super::*;
use crate::provider::github_device::record::{
    companion_id, initial_record, load_current, store_next,
};
use crate::provider::github_device::{GitHubTokens, SignInSlots};

const CLIENT: &str = "Ov23liTestClient0001";
const ACCOUNT: u64 = 4242;
const ACCESS: &str = "ghu_review_host_sign_in_access_7d1e";
const REFRESH: &str = "ghr_review_host_sign_in_refresh_33a0";

fn sign_in() -> GitHubSignIn {
    GitHubSignIn::new(CLIENT, ACCOUNT, "octo-cat", &["repo".to_owned()]).expect("sign-in")
}

fn tokens(access: &str, refresh: &str, expires_in: u64) -> GitHubTokens {
    let now = crate::provider::chatgpt::now_seconds();
    GitHubTokens {
        access_token: Zeroizing::new(access.to_owned()),
        refresh_token: Some(Zeroizing::new(refresh.to_owned())),
        expires_at: Some(now + expires_in),
        refresh_expires_at: Some(now + 1_000_000),
        scopes: vec!["repo".to_owned()],
    }
}

fn first_record() -> Secret {
    initial_record(CLIENT, ACCOUNT, &tokens(ACCESS, REFRESH, 8 * 60 * 60)).expect("record")
}

fn slots(id: &CredentialId) -> SignInSlots<'_> {
    SignInSlots {
        binding_id: id,
        client_id: CLIENT,
        account_id: ACCOUNT,
    }
}

/// Track a sign-in's bound slot and its companion, which no journal names.
fn track_slots(fixture: &Fixture, id: &CredentialId) {
    fixture.track(id);
    fixture.track(&companion_id(id));
}

fn add_signed_in(fixture: &Fixture, store: &mut ControlStore, name: &str) -> ReviewHostAdded {
    let revision = store.revision();
    let added = fixture.stored(
        "add signed-in host",
        store.add_signed_in_review_host(
            &fixture.credentials,
            name,
            &first_record(),
            sign_in(),
            revision,
        ),
    );
    track_slots(fixture, added.binding.id());
    added
}

fn load_token(store: &ControlStore, credentials: &CredentialStore, name: &str) -> Vec<u8> {
    let status = store.review_host(name).expect("host");
    let loaded = store
        .load_review_host(credentials, status.id(), status.rest_origin())
        .expect("load");
    loaded.secret.expose().to_vec()
}

#[test]
fn a_signed_in_host_loads_its_access_token_and_the_journal_names_no_token() {
    let fixture = fixture();
    let mut store = fixture.store();
    let _host = add_signed_in(&fixture, &mut store, "github");
    assert_eq!(
        load_token(&store, &fixture.credentials, "github"),
        ACCESS.as_bytes()
    );
    let status = store.review_host("github").expect("host");
    assert_eq!(status.sign_in(), Some(&sign_in()));
    // The journal is read with the store closed: Windows locks it while open.
    drop(store);
    let bytes = journal(&fixture.data);
    assert!(!contains(&bytes, ACCESS.as_bytes()));
    assert!(!contains(&bytes, REFRESH.as_bytes()));
    assert!(contains(&bytes, CLIENT.as_bytes()));
    // Replay keeps the sign-in, so a reopened store still reads the slots.
    let store = fixture.store();
    assert_eq!(
        store
            .review_host("github")
            .and_then(ReviewHostStatus::sign_in),
        Some(&sign_in())
    );
    assert_eq!(
        load_token(&store, &fixture.credentials, "github"),
        ACCESS.as_bytes()
    );
}

#[test]
fn a_load_reads_the_newest_slot_after_a_refresh() {
    let fixture = fixture();
    let mut store = fixture.store();
    let added = add_signed_in(&fixture, &mut store, "github");
    let current = load_current(&fixture.credentials, slots(added.binding.id())).expect("first");
    store_next(
        &fixture.credentials,
        slots(added.binding.id()),
        &current,
        &tokens("ghu_second", "ghr_second", 8 * 60 * 60),
    )
    .expect("rotate");
    assert_eq!(
        load_token(&store, &fixture.credentials, "github"),
        b"ghu_second"
    );
}

#[test]
fn an_expired_signed_in_token_is_refused_with_its_own_code() {
    let fixture = fixture();
    let mut store = fixture.store();
    let revision = store.revision();
    let record = initial_record(CLIENT, ACCOUNT, &tokens(ACCESS, REFRESH, 5)).expect("record");
    let added = fixture.stored(
        "add",
        store.add_signed_in_review_host(
            &fixture.credentials,
            "github",
            &record,
            sign_in(),
            revision,
        ),
    );
    track_slots(&fixture, added.binding.id());
    let status = store.review_host("github").expect("host");
    let error = store
        .load_review_host(&fixture.credentials, status.id(), status.rest_origin())
        .expect_err("expired");
    assert_eq!(error.code(), "github_token_expired");
}

#[test]
fn signing_in_replaces_a_pasted_token_and_pasting_ends_the_sign_in() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let pasted = add(&fixture, &mut store, &github("github"), SENTINEL);
    assert!(store.plan_github_sign_in("github").expect("plan"));
    let revision = store.revision();
    let set = fixture.stored(
        "sign in",
        store.sign_in_review_host(credentials, "github", &first_record(), sign_in(), revision),
    );
    track_slots(&fixture, set.binding.id());
    assert!(set.orphan.is_none() && set.slot_orphan.is_none());
    assert!(matches!(
        credentials.load(pasted.binding.id()),
        Err(CredentialError::NotFound)
    ));
    assert_eq!(load_token(&store, credentials, "github"), ACCESS.as_bytes());
    // A refresh fills the companion; pasting a token then deletes both slots
    // and ends the session, so nothing reads them again.
    let signed = set.binding.id().clone();
    let current = load_current(credentials, slots(&signed)).expect("first");
    store_next(
        credentials,
        slots(&signed),
        &current,
        &tokens("ghu_2", "ghr_2", 8 * 60 * 60),
    )
    .expect("rotate");
    let revision = store.revision();
    let pasted_again = fixture.stored(
        "paste",
        store.set_review_host_token(credentials, "github", &secret(OTHER_SENTINEL), revision),
    );
    fixture.track(pasted_again.binding.id());
    assert!(pasted_again.orphan.is_none() && pasted_again.slot_orphan.is_none());
    for slot in [signed.clone(), companion_id(&signed)] {
        assert!(matches!(
            credentials.load(&slot),
            Err(CredentialError::NotFound)
        ));
    }
    assert!(
        store
            .review_host("github")
            .and_then(ReviewHostStatus::sign_in)
            .is_none()
    );
    assert_eq!(load_token(&store, credentials, "github"), OTHER_SENTINEL);
    let ended = crate::provider::github_device::stored_access_token(
        &fixture.data,
        credentials,
        slots(&signed),
    )
    .expect_err("ended");
    assert_eq!(ended.code(), "signin_required");
}

#[test]
fn removing_a_signed_in_host_deletes_both_slots() {
    let fixture = fixture();
    let credentials = &fixture.credentials;
    let mut store = fixture.store();
    let added = add_signed_in(&fixture, &mut store, "github");
    let id = added.binding.id().clone();
    let current = load_current(credentials, slots(&id)).expect("first");
    store_next(
        credentials,
        slots(&id),
        &current,
        &tokens("ghu_2", "ghr_2", 8 * 60 * 60),
    )
    .expect("rotate");
    let revision = store.revision();
    let removal = store
        .unbind_review_host("github", revision)
        .expect("unbind")
        .finish(credentials);
    assert!(removal.orphan.is_none() && removal.slot_orphan.is_none());
    for slot in [id.clone(), companion_id(&id)] {
        assert!(matches!(
            credentials.load(&slot),
            Err(CredentialError::NotFound)
        ));
    }
}

/// A refresh contacts only the sign-ins its caller selects: a review start's
/// addressed host, or the hosts a chat turn's workspace can load.
#[test]
fn a_refresh_contacts_only_the_selected_sign_ins() {
    let fixture = fixture();
    let mut store = fixture.store();
    let revision = store.revision();
    // Half an hour left: inside the refresh margin, so a selected sign-in is
    // refreshed.
    let record =
        initial_record(CLIENT, ACCOUNT, &tokens(ACCESS, REFRESH, 30 * 60)).expect("record");
    let added = fixture.stored(
        "add",
        store.add_signed_in_review_host(
            &fixture.credentials,
            "github",
            &record,
            sign_in(),
            revision,
        ),
    );
    track_slots(&fixture, added.binding.id());
    let host_id = store.review_host("github").expect("host").id();
    // The refresh opens the store itself; Windows locks it while open.
    drop(store);
    // A loopback port with nothing listening: a selected refresh fails there.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
    let base = format!("http://{}", closed.local_addr().expect("address"));
    drop(closed);
    let endpoints = crate::provider::github_device::DeviceEndpoints::loopback(&base);
    let cancel = crate::turn::CancelToken::new();

    let none = refresh_github_sign_ins_at(&fixture.data, &endpoints, &|_, _| false, &cancel);
    assert!(none.is_empty(), "{none:?}");
    // Nothing is selected for an unknown host or a workspace bound to none,
    // so GitHub's own addresses are never contacted.
    let other_host = refresh_github_sign_in_of_host(&fixture.data, uuid::Uuid::new_v4(), &cancel);
    assert!(other_host.is_empty(), "{other_host:?}");
    let unbound = crate::policy::WorkspaceId::from_uuid(uuid::Uuid::new_v4()).expect("workspace");
    let unbound = refresh_github_sign_ins_for_workspace(&fixture.data, unbound, &cancel);
    assert!(unbound.is_empty(), "{unbound:?}");

    let selected = refresh_github_sign_ins_at(
        &fixture.data,
        &endpoints,
        &|_, status| status.id() == host_id,
        &cancel,
    );
    assert_eq!(selected.len(), 1, "{selected:?}");
    assert_eq!(selected[0].0, "github");
}

#[test]
fn only_a_github_name_can_sign_in() {
    let fixture = fixture();
    let mut store = fixture.store();
    let _ghe = add(
        &fixture,
        &mut store,
        &enterprise("ghe", "https://ghe.example.com"),
        SENTINEL,
    );
    assert!(matches!(
        store.plan_github_sign_in("ghe"),
        Err(ControlError::ReviewHostRefused(_))
    ));
    assert!(!store.plan_github_sign_in("new-name").expect("a new name"));
    let _host = add_signed_in(&fixture, &mut store, "github");
    // github.com is already recorded, so a second name for it is refused.
    let revision = store.revision();
    let error = store
        .add_signed_in_review_host(
            &fixture.credentials,
            "second",
            &first_record(),
            sign_in(),
            revision,
        )
        .expect_err("duplicate endpoint");
    assert!(matches!(
        error,
        ReviewHostCredentialError::Control(ControlError::ReviewHostRefused(_))
    ));
    let revision = store.revision();
    let error = store
        .sign_in_review_host(
            &fixture.credentials,
            "ghe",
            &first_record(),
            sign_in(),
            revision,
        )
        .expect_err("enterprise");
    assert!(matches!(
        error,
        ReviewHostCredentialError::Control(ControlError::ReviewHostRefused(_))
    ));
}

#[test]
fn replay_refuses_a_sign_in_on_another_kind_or_of_an_invalid_shape() {
    let fixture = fixture();
    let mut store = fixture.store();
    let host = record(
        "ghe",
        ReviewHostKind::GitHubEnterprise,
        Some("https://ghe.example.com"),
        None,
    );
    let revision = store.next_revision().expect("revision");
    assert!(
        store
            .append(
                Action::ReviewHostAdded {
                    host,
                    binding: bound(&new_id()),
                    sign_in: Some(sign_in()),
                },
                revision,
            )
            .is_err()
    );
    let mut bad = sign_in();
    bad.account_id = 0;
    let revision = store.next_revision().expect("revision");
    assert!(
        store
            .append(
                Action::ReviewHostAdded {
                    host: github_record("github"),
                    binding: bound(&new_id()),
                    sign_in: Some(bad),
                },
                revision,
            )
            .is_err()
    );
    assert!(
        GitHubSignIn::new("bad client", ACCOUNT, "octo-cat", &[]).is_err(),
        "the constructor checks the same rules"
    );
}
