//! KAIROS-T-0893 (KAIROS-A-0094) — a team or the organization owns a document
//! and an ADR, in the database layer:
//!
//! - who writes: a member of the owner team, the creator and an admin, for an
//!   edit and for an archive; a board grant gives nothing,
//! - the scope of an agent key: `write_docs`, and a list of boards means the
//!   delivery boards of the owner teams,
//! - the owner of an ADR is the team of the board that it is created on,
//! - the change of the owner, its record and the code prefix,
//! - what reads the owner: the tree of the team, `related_work`, the restore
//!   and the delete of a team.
//!
//! Against real Postgres from the compose stack. The test owns a scratch
//! database.

#[path = "common/scratch.rs"]
mod scratch;

use std::sync::Arc;

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use kairos_core::abac::{EditUse, WRITE_DOCS, may_edit_item};
use kairos_core::key_scope::KeyScope;
use kairos_core::short_code::ItemType;
use kairos_db::items::{self, CreateAdr, CreateDocument, ItemError};
use kairos_db::models::enums::BoardLevel;
use kairos_db::models::teams::{NewTeam, NewTeamMember};
use kairos_db::models::{NewUser, TeamType, User};
use kairos_db::{
    CodePrefix, abac, create_board, key_scope, provision_tenant, run_public_migrations,
};
use uuid::Uuid;

struct Fixture {
    conn: PgConnection,
    /// Robin is in the team web, Sam in the team data, Jamie in none.
    robin: Uuid,
    sam: Uuid,
    jamie: Uuid,
    web: Uuid,
    data: Uuid,
    web_board: Uuid,
    web_adrs: Uuid,
    _guard: scratch::ScratchGuard,
}

fn user(conn: &mut PgConnection, name: &str) -> Uuid {
    diesel::insert_into(kairos_db::schema::users::table)
        .values(NewUser {
            external_id: format!("dex|{name}"),
            user_name: name.into(),
            email: format!("{name}@example.test"),
            display_name: name.into(),
        })
        .returning(User::as_returning())
        .get_result(conn)
        .expect("a user")
        .id
}

fn team(conn: &mut PgConnection, slug: &str, member: Option<Uuid>) -> Uuid {
    use kairos_db::schema::{team_members, teams};
    let id: Uuid = diesel::insert_into(teams::table)
        .values(NewTeam {
            name: slug.to_uppercase(),
            slug: slug.into(),
            team_type: TeamType::StreamAligned,
        })
        .returning(teams::id)
        .get_result(conn)
        .expect("a team");
    if let Some(user_id) = member {
        diesel::insert_into(team_members::table)
            .values(NewTeamMember {
                team_id: id,
                user_id,
            })
            .execute(conn)
            .expect("a member");
    }
    id
}

fn board(
    conn: &mut PgConnection,
    level: BoardLevel,
    slug: &str,
    prefix: &str,
    team: Uuid,
    actor: Uuid,
) -> Uuid {
    create_board(
        conn,
        level,
        slug,
        slug,
        CodePrefix::Given(prefix),
        Some(team),
        Some(actor),
    )
    .expect("a board")
    .id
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
        sql_query(sql)
            .execute(&mut admin)
            .expect("scratch database");
    }
    let guard = scratch::ScratchGuard::new(name);
    let (base, _) = admin_url.rsplit_once('/').expect("a database in the URL");
    let mut conn = PgConnection::establish(&format!("{base}/{name}")).expect("scratch");
    run_public_migrations(&mut conn).expect("public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    sql_query("SET search_path TO org_acme, public")
        .execute(&mut conn)
        .expect("pinning search_path");
    let robin = user(&mut conn, "robin");
    let sam = user(&mut conn, "sam");
    let jamie = user(&mut conn, "jamie");
    let web = team(&mut conn, "web", Some(robin));
    let data = team(&mut conn, "data", Some(sam));
    let web_board = board(&mut conn, BoardLevel::Delivery, "web", "WEB", web, robin);
    board(&mut conn, BoardLevel::Delivery, "data", "DATA", data, robin);
    let web_adrs = board(&mut conn, BoardLevel::Adr, "web-adrs", "WEB", web, robin);
    Fixture {
        conn,
        robin,
        sam,
        jamie,
        web,
        data,
        web_board,
        web_adrs,
        _guard: guard,
    }
}

impl Fixture {
    /// One more connection to the scratch database, on the tenant.
    fn second_connection(&mut self) -> PgConnection {
        #[derive(QueryableByName)]
        struct Name {
            #[diesel(sql_type = diesel::sql_types::Text)]
            name: String,
        }
        let name = sql_query("SELECT current_database()::text AS name")
            .get_result::<Name>(&mut self.conn)
            .expect("the database")
            .name;
        let admin_url = scratch::admin_database_url();
        let (base, _) = admin_url.rsplit_once('/').expect("a database in the URL");
        let mut conn = PgConnection::establish(&format!("{base}/{name}")).expect("scratch");
        sql_query("SET search_path TO org_acme, public")
            .execute(&mut conn)
            .expect("pinning search_path");
        conn
    }

    fn document(&mut self, team: Option<Uuid>, actor: Uuid) -> (Uuid, String) {
        let made = items::create_document(
            &mut self.conn,
            CreateDocument {
                team_id: team,
                title: "Notes",
                content: Some("text"),
                template_id: None,
            },
            actor,
        )
        .expect("a document");
        (made.id, made.short_code)
    }

    fn adr(&mut self, board: Option<Uuid>, actor: Uuid) -> kairos_db::models::items::Adr {
        items::create_adr(
            &mut self.conn,
            CreateAdr {
                board_id: board,
                column_id: None,
                title: "Decision",
                content: "text",
                decision_maker: None,
                decision_date: None,
            },
            actor,
        )
        .expect("an ADR")
    }

    fn edits(&mut self, user: Uuid, item: (ItemType, Uuid), edit_use: EditUse) -> bool {
        let (facts, _) = abac::edit_facts(&mut self.conn, user, false, item.0, item.1, edit_use)
            .expect("edit facts");
        may_edit_item(facts)
    }
}

#[test]
fn a_member_the_creator_and_an_admin_write_and_a_board_grant_does_not() {
    let mut f = fixture("kairos_doc_owner_rights_t0893");
    let (robin, sam, jamie, web, web_board, web_adrs) =
        (f.robin, f.sam, f.jamie, f.web, f.web_board, f.web_adrs);
    let (of_web, _) = f.document(Some(web), jamie);
    let (of_org, _) = f.document(None, jamie);
    let adr = f.adr(Some(web_adrs), jamie);
    assert_eq!(adr.team_id, Some(web), "the team of the board owns the ADR");
    let org_adr = f.adr(None, jamie);
    assert_eq!(org_adr.team_id, None);

    // Sam holds each capability on the two boards of the team web.
    for board in [web_board, web_adrs] {
        abac::grant_capability(&mut f.conn, board, sam, "*", robin).expect("a grant");
    }
    for edit_use in [EditUse::Edit, EditUse::Archive] {
        for item in [(ItemType::Document, of_web), (ItemType::Adr, adr.id)] {
            assert!(f.edits(robin, item, edit_use), "a member: {item:?}");
            assert!(f.edits(jamie, item, edit_use), "the creator: {item:?}");
            assert!(!f.edits(sam, item, edit_use), "a grant: {item:?}");
        }
        for item in [(ItemType::Document, of_org), (ItemType::Adr, org_adr.id)] {
            assert!(!f.edits(robin, item, edit_use), "no admin: {item:?}");
            assert!(f.edits(jamie, item, edit_use), "the creator: {item:?}");
        }
    }
    // The set of the cascade gives the same answers.
    let facts = abac::edit_facts_of_items(
        &mut f.conn,
        "acme",
        robin,
        &[of_web, of_org, adr.id, org_adr.id],
    )
    .expect("the facts of the set");
    for (id, expected) in [
        (of_web, true),
        (of_org, false),
        (adr.id, true),
        (org_adr.id, false),
    ] {
        assert_eq!(may_edit_item(facts[&id].facts), expected);
    }
    // An admin writes all; only an admin makes one of the organization.
    let may = |conn: &mut PgConnection, admin, team| {
        abac::may_write_docs(conn, admin, robin, team).expect("the right")
    };
    assert!(may(&mut f.conn, true, None));
    assert!(!may(&mut f.conn, false, None));
    assert!(may(&mut f.conn, false, Some(web)));
}

#[test]
fn an_agent_key_with_boards_writes_the_docs_of_their_teams_only() {
    let mut f = fixture("kairos_doc_owner_scope_t0893");
    let (robin, web, data) = (f.robin, f.web, f.data);
    let (web_board, web_adrs) = (f.web_board, f.web_adrs);
    let (of_web, _) = f.document(Some(web), robin);
    let (of_data, _) = f.document(Some(data), robin);
    let (of_org, _) = f.document(None, robin);
    let adr = f.adr(Some(web_adrs), robin);
    let scope = |capability: &str, boards: Option<Vec<Uuid>>| {
        Some((
            robin,
            Arc::new(KeyScope {
                capabilities: [capability.to_string()].into(),
                boards: boards.map(|b| b.into_iter().collect()),
            }),
        ))
    };
    // Robin created each of them, so only the scope can refuse.
    let mut writes = |scope, item: (ItemType, Uuid)| {
        key_scope::with_scope(scope, || f.edits(robin, item, EditUse::Edit))
    };
    let document = |id| (ItemType::Document, id);
    for id in [of_web, of_data, of_org] {
        assert!(writes(scope(WRITE_DOCS, None), document(id)));
        assert!(!writes(scope("manage_tasks", None), document(id)));
    }
    let web_only = || scope(WRITE_DOCS, Some(vec![web_board]));
    assert!(writes(web_only(), document(of_web)));
    assert!(!writes(web_only(), document(of_data)), "a different team");
    assert!(
        !writes(web_only(), document(of_org)),
        "no board stands for it"
    );
    // An ADR has its own board until KAIROS-T-0894, as before.
    assert!(!writes(web_only(), (ItemType::Adr, adr.id)));
    let adrs_only = || scope(WRITE_DOCS, Some(vec![web_adrs]));
    assert!(writes(adrs_only(), (ItemType::Adr, adr.id)));
    assert!(!writes(adrs_only(), document(of_web)));
}

/// The owner team is the prior of `related_work` for each pair of documents
/// and ADRs; a task has its board only.
#[test]
fn the_same_owner_team_relates_documents_and_adrs() {
    let mut f = fixture("kairos_doc_owner_related_t0893");
    let (robin, web, data) = (f.robin, f.web, f.data);
    let more_adrs = board(
        &mut f.conn,
        BoardLevel::Adr,
        "data-adrs",
        "DATA",
        data,
        robin,
    );
    let (web_doc, _) = f.document(Some(web), robin);
    let (web_doc_two, _) = f.document(Some(web), robin);
    let (data_doc, _) = f.document(Some(data), robin);
    let (org_doc, _) = f.document(None, robin);
    let (org_doc_two, _) = f.document(None, robin);
    let web_adr = f.adr(Some(f.web_adrs), robin).id;
    let web_adr_two = f.adr(Some(f.web_adrs), robin).id;
    let data_adr = f.adr(Some(more_adrs), robin).id;
    let org_adr = f.adr(None, robin).id;
    let task = items::create_task(
        &mut f.conn,
        items::CreateTask {
            board_id: f.web_board,
            column_id: None,
            title: "Work",
            content: "text",
            task_type: kairos_db::models::enums::TaskType::Task,
            work_class: kairos_db::models::enums::WorkClass::Planned,
            repository_id: None,
        },
        robin,
    )
    .expect("a task")
    .id;
    for (a, b, same) in [
        (web_doc, web_doc_two, true),
        (web_adr, web_adr_two, true),
        (web_doc, web_adr, true),
        (web_doc, data_doc, false),
        (web_adr, data_adr, false),
        (web_doc, data_adr, false),
        (org_doc, org_doc_two, false),
        (org_doc, org_adr, false),
        (task, web_doc, false),
        (task, web_adr, false),
    ] {
        for (from, to) in [(a, b), (b, a)] {
            let facts = kairos_db::embeddings::graph_facts(&mut f.conn, from, &[to]);
            assert_eq!(facts.expect("facts")[0].same_board, same, "{from} {to}");
        }
    }
}

/// The delete of the team and the create of an ADR at the same time: the
/// create waits for the team, and finds none.
#[test]
fn a_create_of_an_adr_waits_for_the_delete_of_its_team() {
    let mut f = fixture("kairos_doc_owner_adr_race_t0893");
    let (robin, web, web_adrs) = (f.robin, f.web, f.web_adrs);
    let mut other = f.second_connection();
    sql_query("BEGIN").execute(&mut f.conn).expect("begin");
    sql_query("UPDATE teams SET deleted_at = now() WHERE id = $1")
        .bind::<diesel::sql_types::Uuid, _>(web)
        .execute(&mut f.conn)
        .expect("the delete of the team");
    let create = std::thread::spawn(move || {
        items::create_adr(
            &mut other,
            CreateAdr {
                board_id: Some(web_adrs),
                column_id: None,
                title: "Late",
                content: "text",
                decision_maker: None,
                decision_date: None,
            },
            robin,
        )
        .map(|adr| adr.short_code)
    });
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(!create.is_finished(), "the create waits for the team");
    sql_query("COMMIT").execute(&mut f.conn).expect("commit");
    let refused = create.join().expect("the thread");
    assert!(
        matches!(refused, Err(ItemError::TeamNotFound(team)) if team == web),
        "{refused:?}"
    );
    assert!(
        items::live_docs_of_team(&mut f.conn, web)
            .expect("the items of the team")
            .is_empty()
    );
}

#[test]
fn a_change_of_owner_keeps_the_code_and_each_reader_follows() {
    let mut f = fixture("kairos_doc_owner_change_t0893");
    let (robin, web, data) = (f.robin, f.web, f.data);
    let (doc, code) = f.document(Some(web), robin);
    assert_eq!(code, "WEB-D-0001");
    let (near, _) = f.document(Some(data), robin);
    let (of_org, org_code) = f.document(None, robin);
    assert_eq!(org_code, "ACME-D-0001", "the prefix of the organization");

    let related = |conn: &mut PgConnection, a: Uuid, b: Uuid| {
        kairos_db::embeddings::graph_facts(conn, a, &[b]).expect("facts")[0].same_board
    };
    let tree = |conn: &mut PgConnection, team: Uuid| -> Vec<String> {
        kairos_db::team_pages::team_tree_items(conn, team)
            .expect("the tree")
            .into_iter()
            .map(|item| item.short_code)
            .collect()
    };
    assert!(!related(&mut f.conn, doc, near));
    assert_eq!(tree(&mut f.conn, web), ["WEB-D-0001"]);

    let change = items::set_document_owner(&mut f.conn, doc, Some(data), robin).expect("a change");
    assert!(change.changed);
    assert_eq!(change.from, Some(web));
    assert_eq!(change.document.team_id, Some(data));
    assert_eq!(change.document.short_code, "WEB-D-0001", "the code stays");
    assert_eq!(change.document.version, 1, "not an edit of the content");
    assert!(related(&mut f.conn, doc, near), "the same owner team");
    assert!(!related(&mut f.conn, doc, of_org));
    assert!(tree(&mut f.conn, web).is_empty());
    assert_eq!(tree(&mut f.conn, data), ["DATA-D-0001", "WEB-D-0001"]);

    // The same owner writes nothing; an unknown team is refused.
    let again = items::set_document_owner(&mut f.conn, doc, Some(data), robin).expect("again");
    assert!(!again.changed);
    assert!(matches!(
        items::set_document_owner(&mut f.conn, doc, Some(Uuid::nil()), robin),
        Err(ItemError::TeamNotFound(_))
    ));
    items::set_document_owner(&mut f.conn, doc, None, robin).expect("to the organization");
    #[derive(QueryableByName)]
    struct Details {
        #[diesel(sql_type = diesel::sql_types::Text)]
        details: String,
    }
    let log: Vec<Details> = sql_query(
        "SELECT details FROM activity_log WHERE entity_id = $1 AND action = 'update' \
          ORDER BY occurred_at",
    )
    .bind::<diesel::sql_types::Uuid, _>(doc)
    .load(&mut f.conn)
    .expect("the activity");
    let log: Vec<&str> = log.iter().map(|d| d.details.as_str()).collect();
    assert_eq!(log, ["owner:web->data", "owner:data->organization"]);
}

#[test]
fn a_deleted_team_owns_nothing_new_and_blocks_a_restore() {
    let mut f = fixture("kairos_doc_owner_deleted_t0893");
    let (robin, web, web_adrs) = (f.robin, f.web, f.web_adrs);
    let (live, code) = f.document(Some(web), robin);
    let (archived, _) = f.document(Some(web), robin);
    let adr = f.adr(Some(web_adrs), robin);
    kairos_db::soft_delete_item(&mut f.conn, ItemType::Document, archived, robin).expect("archive");
    let owned = items::live_docs_of_team(&mut f.conn, web).expect("the docs of the team");
    assert_eq!(owned, [adr.short_code.clone(), code]);

    sql_query("UPDATE teams SET deleted_at = now() WHERE slug = 'web'")
        .execute(&mut f.conn)
        .expect("a deleted team");
    let refused = items::create_document(
        &mut f.conn,
        CreateDocument {
            team_id: Some(web),
            title: "Late",
            content: None,
            template_id: None,
        },
        robin,
    );
    assert!(matches!(refused, Err(ItemError::TeamNotFound(id)) if id == web));
    let blocked = items::restore_item(&mut f.conn, ItemType::Document, archived, robin)
        .expect("restore")
        .expect_err("the owner is gone");
    assert_eq!(blocked.missing, ["its owner team (deleted)"]);
    let _ = live;
}
