//! KAIROS-T-0894 (KAIROS-A-0095) — the state of an ADR, in the database layer:
//!
//! - the mark needs who decided and when, and a reopen takes it back,
//! - a `supersedes` edge gives and takes `superseded`: a draft source, two
//!   sources, a chain, an archived source, and a target that was a draft,
//! - a source that is decided while its edge is written,
//! - no ADR board can be made.
//!
//! Against real Postgres from the compose stack. Each test owns a scratch
//! database.

#[path = "common/scratch.rs"]
mod scratch;

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use kairos_core::short_code::ItemType;
use kairos_db::adrs::{self, AdrError, DecisionChange};
use kairos_db::items::{self, CreateAdr};
use kairos_db::models::enums::{AdrState, BoardLevel, RelationshipType};
use kairos_db::{CodePrefix, create_board, graph, provision_tenant, run_public_migrations};
use uuid::Uuid;

struct Fixture {
    conn: PgConnection,
    url: String,
    robin: Uuid,
    _guard: scratch::ScratchGuard,
}

fn connect(url: &str) -> PgConnection {
    let mut conn = PgConnection::establish(url).expect("the scratch database");
    sql_query("SET search_path TO org_acme, public")
        .execute(&mut conn)
        .expect("the tenant");
    conn
}

fn fixture(base_name: &str) -> Fixture {
    let admin_url = scratch::admin_database_url();
    let name: &'static str = Box::leak(scratch::scratch_db_name(base_name).into_boxed_str());
    let mut admin = PgConnection::establish(&admin_url)
        .expect("compose postgres (is the stack up? `angreal services up`)");
    for sql in [
        format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
        format!("CREATE DATABASE {name}"),
    ] {
        sql_query(sql).execute(&mut admin).expect("scratch");
    }
    let guard = scratch::ScratchGuard::new(name);
    let (base, _) = admin_url.rsplit_once('/').expect("a database in the URL");
    let url = format!("{base}/{name}");
    let mut conn = PgConnection::establish(&url).expect("scratch");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    Fixture {
        conn: connect(&url),
        url,
        robin: Uuid::new_v4(),
        _guard: guard,
    }
}

fn decision(maker: &str, date: &str) -> DecisionChange {
    DecisionChange {
        maker: Some(Some(maker.to_string())),
        date: Some(Some(date.parse().expect("a date"))),
    }
}

impl Fixture {
    fn draft(&mut self, title: &str) -> Uuid {
        items::create_adr(
            &mut self.conn,
            CreateAdr {
                team_id: None,
                title,
                content: "text",
                decision_maker: None,
                decision_date: None,
            },
            self.robin,
        )
        .expect("an ADR")
        .id
    }

    fn decide(&mut self, id: Uuid) {
        adrs::decide(
            &mut self.conn,
            id,
            &decision("Robin", "2026-12-27"),
            self.robin,
        )
        .expect("the mark");
    }

    fn decided(&mut self, title: &str) -> Uuid {
        let id = self.draft(title);
        self.decide(id);
        id
    }

    fn supersede(&mut self, source: Uuid, target: Uuid) {
        let edge = RelationshipType::Supersedes;
        graph::link_items(&mut self.conn, source, target, edge, self.robin).expect("the edge");
    }

    fn unlink(&mut self, source: Uuid, target: Uuid) {
        let edge = RelationshipType::Supersedes;
        graph::unlink_items(&mut self.conn, source, target, edge, self.robin).expect("unlink");
    }

    fn state(&mut self, id: Uuid) -> AdrState {
        use kairos_db::schema::adrs::dsl;
        dsl::adrs
            .filter(dsl::id.eq(id))
            .select(dsl::state)
            .first(&mut self.conn)
            .expect("the state")
    }

    fn log(&mut self, id: Uuid) -> Vec<String> {
        use kairos_db::schema::activity_log::dsl;
        dsl::activity_log
            .filter(dsl::entity_id.eq(id))
            .order((dsl::occurred_at.asc(), dsl::id.asc()))
            .select(dsl::details)
            .load(&mut self.conn)
            .expect("the log")
    }
}

#[test]
fn the_mark_needs_who_and_when_and_a_reopen_takes_it_back() {
    let mut f = fixture("kairos_adr_mark_t0894");
    let robin = f.robin;
    let id = f.draft("One store");
    assert_eq!(f.state(id), AdrState::Draft);

    // Each missing field is named, a blank name too, and nothing is written.
    let refused = |f: &mut Fixture, change: DecisionChange| match adrs::decide(
        &mut f.conn,
        id,
        &change,
        robin,
    ) {
        Err(AdrError::DecisionIncomplete { missing, .. }) => missing,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        refused(&mut f, DecisionChange::default()),
        ["decision_maker", "decision_date"]
    );
    let blank = decision("  ", "2026-12-27");
    assert_eq!(refused(&mut f, blank), ["decision_maker"]);
    assert_eq!(f.state(id), AdrState::Draft);

    // The date first, as a field of a draft. The mark takes what is there.
    let date = DecisionChange {
        date: Some("2026-12-26".parse().ok()),
        ..Default::default()
    };
    let set = adrs::set_decision(&mut f.conn, id, &date, robin).expect("the date");
    assert_eq!((set.adr.state, set.changed), (AdrState::Draft, true));
    let maker = DecisionChange {
        maker: Some(Some(" Robin Park ".into())),
        ..Default::default()
    };
    let done = adrs::decide(&mut f.conn, id, &maker, robin).expect("the mark");
    assert_eq!(done.adr.state, AdrState::Decided);
    assert_eq!(done.adr.decision_maker.as_deref(), Some("Robin Park"));
    assert_eq!(done.adr.version, 1, "not an edit of the content");
    let again = adrs::decide(&mut f.conn, id, &maker, robin).expect("again");
    assert!(!again.changed, "the same mark writes nothing");

    // A correction, and no field of a decided ADR goes.
    adrs::set_decision(&mut f.conn, id, &decision("Sam", "2026-12-25"), robin).expect("correct");
    let cleared = DecisionChange {
        maker: Some(None),
        ..Default::default()
    };
    assert!(matches!(
        adrs::set_decision(&mut f.conn, id, &cleared, robin),
        Err(AdrError::DecisionIncomplete { .. })
    ));

    let back = adrs::reopen(&mut f.conn, id, robin).expect("reopen");
    assert_eq!(back.adr.state, AdrState::Draft);
    assert_eq!(back.adr.decision_maker.as_deref(), Some("Sam"));
    adrs::set_decision(&mut f.conn, id, &cleared, robin).expect("a draft can lose the name");
    assert_eq!(
        f.log(id)[1..],
        [
            "decision date:2026-12-26 maker:none",
            "adr_state:draft->decided date:2026-12-26 maker:Robin Park",
            "decision date:2026-12-25 maker:Sam",
            "adr_state:decided->draft date:2026-12-25 maker:Sam",
            "decision date:2026-12-25 maker:none",
        ]
    );
}

#[test]
fn a_supersedes_edge_gives_and_takes_the_state() {
    use AdrState::{Decided, Draft, Superseded};
    let mut f = fixture("kairos_adr_supersede_t0894");
    let robin = f.robin;
    let old = f.decided("old");
    let new = f.draft("new");
    // A draft changes nothing until it is decided.
    f.supersede(new, old);
    assert_eq!(f.state(old), Decided);
    f.decide(new);
    assert_eq!((f.state(new), f.state(old)), (Decided, Superseded));
    let by = f.log(old).pop().expect("a row");
    assert!(
        by.starts_with("adr_state:decided->superseded by:ACME-A-"),
        "{by}"
    );

    // By hand: refused, and the refusal names the source.
    for result in [
        adrs::reopen(&mut f.conn, old, robin),
        adrs::decide(&mut f.conn, old, &DecisionChange::default(), robin),
    ] {
        assert!(matches!(result, Err(AdrError::Superseded { by, .. }) if by == "ACME-A-0002"));
    }

    // Two sources: the target stays superseded while one of them counts.
    let second = f.decided("second");
    f.supersede(second, old);
    f.unlink(new, old);
    assert_eq!(f.state(old), Superseded);
    items::soft_delete_item(&mut f.conn, ItemType::Adr, second, robin).expect("archive");
    assert_eq!(f.state(old), Decided, "the last source is in the archive");
    items::restore_item(&mut f.conn, ItemType::Adr, second, robin)
        .expect("restore")
        .expect("nothing is missing");
    assert_eq!(f.state(old), Superseded);
    adrs::reopen(&mut f.conn, second, robin).expect("back to draft");
    assert_eq!(f.state(old), Decided, "a draft supersedes nothing");
    f.decide(second);

    // A chain: `third` supersedes `second`, and `old` stays superseded.
    let third = f.decided("third");
    f.supersede(third, second);
    assert_eq!((f.state(second), f.state(old)), (Superseded, Superseded));
    f.unlink(third, second);
    assert_eq!((f.state(second), f.state(old)), (Decided, Superseded));

    // A target that was a draft is a draft again: nobody decided it. While it
    // is superseded, it does not count as a source either.
    let idea = f.draft("idea");
    let below = f.decided("below");
    f.supersede(idea, below);
    f.supersede(third, idea);
    assert_eq!((f.state(idea), f.state(below)), (Superseded, Decided));
    f.unlink(third, idea);
    assert_eq!((f.state(idea), f.state(below)), (Draft, Decided));

    // An archived target follows too.
    f.supersede(third, below);
    items::soft_delete_item(&mut f.conn, ItemType::Adr, below, robin).expect("archive");
    f.unlink(third, below);
    assert_eq!(f.state(below), Decided);

    // Old data: superseded with no source. The mark takes it out.
    sql_query("UPDATE adrs SET state = 'superseded', superseded_from = 'decided' WHERE id = $1")
        .bind::<diesel::sql_types::Uuid, _>(third)
        .execute(&mut f.conn)
        .expect("old data");
    f.decide(third);
    assert_eq!(f.state(third), Decided);
}

/// The source is decided in one transaction while a second one writes its
/// edge: the edge waits for the source, and the target is superseded.
#[test]
fn an_edge_and_the_mark_of_its_source_at_the_same_time() {
    let mut f = fixture("kairos_adr_race_t0894");
    let robin = f.robin;
    let old = f.decided("old");
    let new = f.draft("new");
    let mut other = connect(&f.url);
    let link = f
        .conn
        .transaction::<_, diesel::result::Error, _>(|conn| {
            adrs::decide(conn, new, &decision("Robin", "2026-12-27"), robin).expect("the mark");
            let link = std::thread::spawn(move || {
                graph::link_items(&mut other, new, old, RelationshipType::Supersedes, robin)
                    .map(|_| ())
            });
            std::thread::sleep(std::time::Duration::from_millis(400));
            assert!(!link.is_finished(), "the edge waits for the source");
            Ok(link)
        })
        .expect("commit");
    link.join().expect("the thread").expect("the edge");
    assert_eq!(f.state(old), AdrState::Superseded);
}

#[test]
fn no_adr_board_can_be_made() {
    let mut f = fixture("kairos_no_adr_board_t0894");
    let refused = create_board(
        &mut f.conn,
        BoardLevel::Adr,
        "Decisions",
        "decisions",
        CodePrefix::FromSlug,
        None,
        None,
    );
    assert!(matches!(
        refused,
        Err(kairos_db::boards::BoardError::NoAdrBoards)
    ));
    let insert = sql_query(
        "INSERT INTO boards (name, slug, board_level, code_prefix) \
         VALUES ('x', 'x', 'adr', 'XX')",
    )
    .execute(&mut f.conn);
    assert!(insert.is_err(), "the CHECK of the table");
    let live: i64 = kairos_db::schema::boards::table
        .count()
        .get_result(&mut f.conn)
        .expect("the boards");
    assert_eq!(live, 2, "strategy and initiatives");
}
