//! Integration test for the KAIROS-T-0020 endpoint families —
//! relationships, item metadata, metadata definitions, templates, content
//! history, and the activity log — through the typed
//! `kairos_client::KairosClient` against the booted production router on a
//! real port (contracts per KAIROS-S-0005 / A-0003 / A-0004 / A-0006).
//!
//! Runs against the LIVE compose stack (`angreal services up`): real
//! Postgres and the real Dex issuer (tokens via the password grant, see
//! `tests/common/mod.rs`). For isolation the test owns the uniquely named
//! scratch database `kairos_meta_t0020_test`; the shared `kairos` database
//! is never touched (shared-services discipline).
//!
//! Cast (per KAIROS-A-0006):
//! - `svc`   — org ADMIN: the only role allowed to write metadata
//!   definitions and templates. Relationships take the link rule
//!   (COLLIERY-T-0228): a member who can edit one end writes the edge,
//! - `alice` — org member in the team `writers`, with `manage_initiatives` on
//!   the initiative board and `manage_tasks` on the delivery board,
//! - `bob`   — org member with NO grants, who created nothing (the 403
//!   matrix; reads only).

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use diesel::pg::PgConnection;
use diesel::prelude::*;
use diesel::sql_query;
use reqwest::Method;
use uuid::Uuid;

use common::{
    AUDIENCE, ISSUER, base_config, drop_scratch_db, recreate_scratch_db, spawn_server, user_token,
    with_database,
};
use kairos_client::types::{
    CreateDocumentRequest, CreateInitiativeRequest, CreateTaskRequest, Pagination,
    UpdateContentRequest,
};
use kairos_client::types_meta::{
    ActivityQuery, CreateMetadataDefinitionRequest, CreateRelationshipRequest,
    CreateTemplateRequest, ItemMetadataResponse, MetadataValue, RelationshipGroup,
    TemplateMetadataEntry, TemplateSection, UpdateMetadataDefinitionRequest, UpdateMetadataRequest,
    UpdateTemplateRequest,
};
use kairos_client::types_search::{SearchFilter, SearchRequest};
use kairos_client::{EntityKind, Error};
use kairos_db::models::{BoardLevel, NewOrganizationMember, OrgRole};
use kairos_db::schema::{boards, organization_members, organizations, users};
use kairos_db::{TenantPool, abac, provision_tenant, run_public_migrations};
use kairos_server::app;
use kairos_server::middleware::auth::Authenticator;

/// Uniquely named scratch database for this test binary.
const SCRATCH_DB: &str = "kairos_meta_t0020_test";

/// `public.users.id` by email (JIT-provisioned by a first request).
fn user_id(conn: &mut PgConnection, email: &str) -> Uuid {
    users::table
        .filter(users::email.eq(email))
        .select(users::id)
        .first(conn)
        .unwrap_or_else(|e| panic!("user {email} not provisioned: {e}"))
}

/// The tenant board of a level.
fn board_id(conn: &mut PgConnection, level: BoardLevel) -> Uuid {
    boards::table
        .filter(boards::board_level.eq(level))
        .filter(boards::deleted_at.is_null())
        .select(boards::id)
        .first(conn)
        .unwrap_or_else(|e| panic!("no {level} board: {e}"))
}

/// Unwrap an expected API rejection (panics on success).
fn rejection<T: std::fmt::Debug>(result: Result<T, Error>) -> Error {
    match result {
        Ok(value) => panic!("expected an API rejection, got success: {value:?}"),
        Err(err) => err,
    }
}

/// The group of `relationship` in one direction of a relationships
/// response, if present.
fn rel_group<'a>(
    groups: &'a [RelationshipGroup],
    relationship: &str,
) -> Option<&'a RelationshipGroup> {
    groups.iter().find(|g| g.relationship == relationship)
}

/// The metadata value entry for `slug` in an item-metadata response, if
/// present.
fn metadata_value<'a>(body: &'a ItemMetadataResponse, slug: &str) -> Option<&'a MetadataValue> {
    body.values.iter().find(|value| value.slug == slug)
}

/// A one-entry metadata PATCH body (`None` clears the slug).
fn metadata_patch(slug: &str, value: Option<&str>) -> UpdateMetadataRequest {
    UpdateMetadataRequest {
        values: BTreeMap::from([(slug.to_string(), value.map(str::to_string))]),
    }
}

#[tokio::test]
async fn meta_endpoints_against_live_stack() {
    // --- scratch database + tenant ------------------------------------------
    let mut admin_conn = recreate_scratch_db(SCRATCH_DB);
    let scratch_url = with_database(&common::admin_database_url(), SCRATCH_DB);
    let mut conn = PgConnection::establish(&scratch_url).expect("connecting to scratch database");
    run_public_migrations(&mut conn).expect("running public migrations");
    provision_tenant(&mut conn, "acme", "Acme Inc").expect("provisioning acme");
    let org_id: Uuid = organizations::table
        .filter(organizations::slug.eq("acme"))
        .select(organizations::id)
        .first(&mut conn)
        .expect("acme org row");

    // --- live server + typed clients ------------------------------------------
    let http = reqwest::Client::new();
    let alice_token = user_token(&http, "alice").await;
    let bob_token = user_token(&http, "bob").await;
    let svc_token = user_token(&http, "svc").await;

    let pool = TenantPool::new(&scratch_url, 4).await.expect("pool");
    let auth = Arc::new(
        Authenticator::discover(ISSUER, AUDIENCE)
            .await
            .expect("OIDC discovery against live Dex"),
    );
    let router = app::router(app::state_with(
        base_config(&scratch_url),
        pool.clone(),
        auth,
    ));
    let server = spawn_server(router).await;
    let alice = server.client(&alice_token, "acme");
    let bob = server.client(&bob_token, "acme");
    let svc = server.client(&svc_token, "acme");

    // --- JIT-provision the three users, then grant membership ----------------
    for client in [&alice, &bob, &svc] {
        let err = rejection(client.activity(&ActivityQuery::default()).await);
        assert!(matches!(err, Error::Forbidden { .. }), "{err}");
        assert_eq!(err.code(), Some("MEMBERSHIP_REQUIRED"), "{err}");
    }
    let alice_id = user_id(&mut conn, "alice@kairos.test");
    let bob_id = user_id(&mut conn, "bob@kairos.test");
    let svc_id = user_id(&mut conn, "svc@kairos.test");
    for (user_id, role) in [
        (alice_id, OrgRole::Member),
        (bob_id, OrgRole::Member),
        (svc_id, OrgRole::Admin),
    ] {
        diesel::insert_into(organization_members::table)
            .values(NewOrganizationMember {
                organization_id: org_id,
                user_id,
                role,
            })
            .execute(&mut conn)
            .expect("granting membership");
    }

    // --- tenant-schema seeding (delivery board, alice's grants) --------------
    sql_query("SET search_path TO org_acme, public")
        .execute(&mut conn)
        .expect("pinning seeding connection to the tenant schema");
    // COLLIERY-T-0230: a delivery board always has a team.
    let delivery_team = common::seed_team(&mut conn, "Delivery Team", "delivery-team");
    kairos_db::create_board(
        &mut conn,
        BoardLevel::Delivery,
        "Delivery",
        "delivery",
        kairos_db::CodePrefix::FromSlug,
        Some(delivery_team),
        None,
    )
    .expect("creating the delivery board");
    let initiative_board = board_id(&mut conn, BoardLevel::Initiative);
    let delivery_board = board_id(&mut conn, BoardLevel::Delivery);
    for (board, capability) in [
        (initiative_board, "manage_initiatives"),
        (delivery_board, "manage_tasks"),
    ] {
        abac::grant_capability(&mut conn, board, alice_id, capability, svc_id)
            .expect("granting alice capability");
    }
    common::docs_team(&mut conn, "writers", &[alice_id]);

    // --- fixture items via the API -------------------------------------------
    let initiative = alice
        .create_initiative(&CreateInitiativeRequest {
            board_id: initiative_board.to_string(),
            column_id: None,
            title: "Ship M2".into(),
            content: String::new(),
            complexity: None,
            bucket_type: None,
            parent: None,
        })
        .await
        .expect("creating initiative");
    let initiative_code = initiative.short_code.clone();

    let mut task_codes = Vec::new();
    for title in ["Wire endpoints", "Write tests"] {
        let task = alice
            .create_task(&CreateTaskRequest {
                board_id: Some(delivery_board.to_string()),
                repository: None,
                column_id: None,
                title: title.into(),
                content: String::new(),
                task_type: None,
                work_class: None,
                team_id: None,
                from_team: None,
                parent: None,
            })
            .await
            .expect("creating task");
        task_codes.push((task.short_code.clone(), task.id.clone()));
    }
    let (t1_code, t1_id) = task_codes[0].clone();
    let (t2_code, _) = task_codes[1].clone();

    let document = alice
        .create_document(&CreateDocumentRequest {
            team: Some("writers".into()),
            organization: false,
            title: "Spec".into(),
            content: None,
            template_id: None,
            parent_short_code: Some(initiative_code.clone()),
        })
        .await
        .expect("creating document");
    let doc_code = document.short_code.clone();

    // ==========================================================================
    // Relationships: the link rule, typed 422s, grouped both-direction GET
    // ==========================================================================
    // COLLIERY-T-0228: no relationship type needs the admin role. Until
    // then this place asserted that `informs` by a member is a 403 with
    // `required_role: admin`. It is replaced by the two halves of the link
    // rule.
    //
    // The negative half: bob can edit neither end (he created nothing and
    // holds no grant), so the edge is a 403 that names the capability.
    let informs_request = CreateRelationshipRequest {
        source_short_code: doc_code.clone(),
        target_short_code: initiative_code.clone(),
        relationship: "informs".into(),
    };
    let err = rejection(bob.create_relationship(&informs_request).await);
    match &err {
        Error::Forbidden {
            code,
            details,
            capability,
            message,
        } => {
            assert_eq!(code, "FORBIDDEN");
            assert_eq!(capability.as_deref(), Some("write_docs"));
            assert_eq!(details["relationship"], "informs");
            assert_eq!(
                details["any_of"][1]["required_capability"],
                "manage_initiatives"
            );
            assert!(details.get("required_role").is_none(), "{details}");
            assert!(
                message.contains("the team that owns the source")
                    && message.contains("manage_initiatives"),
                "{message}"
            );
        }
        other => panic!("expected Forbidden, got {other}"),
    }
    // The positive half: alice can edit the two ends, and she is a member.
    let informs = alice
        .create_relationship(&informs_request)
        .await
        .expect("a member who can edit the document links it with informs");
    assert_eq!(informs.relationship, "informs");
    // The type rules are as they were: `informs` runs from a document or an
    // ADR. The refusal is about the edge, so it is a 422 and not a 403.
    let err = rejection(
        alice
            .create_relationship(&CreateRelationshipRequest {
                source_short_code: initiative_code.clone(),
                target_short_code: t1_code.clone(),
                relationship: "informs".into(),
            })
            .await,
    );
    match &err {
        Error::Other { status, code, .. } => {
            assert_eq!(*status, 422);
            assert_eq!(code, "RELATIONSHIP_RULE");
        }
        other => panic!("expected RELATIONSHIP_RULE, got {other}"),
    }

    // A member who manages both boards links initiative -> task (parent).
    let parent_request = CreateRelationshipRequest {
        source_short_code: initiative_code.clone(),
        target_short_code: t1_code.clone(),
        relationship: "parent".into(),
    };
    let edge = alice
        .create_relationship(&parent_request)
        .await
        .expect("linking initiative -> task");
    assert_eq!(edge.relationship, "parent");

    // Duplicate edge -> 422 ALREADY_LINKED.
    let err = rejection(svc.create_relationship(&parent_request).await);
    match &err {
        Error::Other { status, code, .. } => {
            assert_eq!(*status, 422);
            assert_eq!(code, "ALREADY_LINKED");
        }
        other => panic!("expected 422 ALREADY_LINKED, got {other}"),
    }

    // Type-rule matrix violation (task cannot parent an initiative).
    let err = rejection(
        svc.create_relationship(&CreateRelationshipRequest {
            source_short_code: t1_code.clone(),
            target_short_code: initiative_code.clone(),
            relationship: "parent".into(),
        })
        .await,
    );
    match &err {
        Error::Other { status, code, .. } => {
            assert_eq!(*status, 422);
            assert_eq!(code, "RELATIONSHIP_RULE");
        }
        other => panic!("expected 422 RELATIONSHIP_RULE, got {other}"),
    }

    // Cycle: t1 blocks t2, then t2 blocks t1 -> 422 CYCLE_DETECTED.
    let blocks_edge = svc
        .create_relationship(&CreateRelationshipRequest {
            source_short_code: t1_code.clone(),
            target_short_code: t2_code.clone(),
            relationship: "blocks".into(),
        })
        .await
        .expect("linking t1 blocks t2");
    let blocks_edge_id = blocks_edge.id.clone();
    let err = rejection(
        svc.create_relationship(&CreateRelationshipRequest {
            source_short_code: t2_code.clone(),
            target_short_code: t1_code.clone(),
            relationship: "blocks".into(),
        })
        .await,
    );
    match &err {
        Error::Other { status, code, .. } => {
            assert_eq!(*status, 422);
            assert_eq!(code, "CYCLE_DETECTED");
        }
        other => panic!("expected 422 CYCLE_DETECTED, got {other}"),
    }

    // Unknown endpoint / unknown relationship value -> 422 VALIDATION.
    let err = rejection(
        svc.create_relationship(&CreateRelationshipRequest {
            source_short_code: "ACME-T-9999".into(),
            target_short_code: t1_code.clone(),
            relationship: "blocks".into(),
        })
        .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );
    let err = rejection(
        svc.create_relationship(&CreateRelationshipRequest {
            source_short_code: t1_code.clone(),
            target_short_code: t2_code.clone(),
            relationship: "buddies".into(),
        })
        .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );

    // GET is open tenant-wide (bob), grouped by type, both directions.
    let body = bob
        .relationships(EntityKind::Task, &t1_code)
        .await
        .expect("t1 relationships");
    assert_eq!(body.short_code, t1_code);
    let incoming_parent = rel_group(&body.incoming, "parent").expect("incoming parent group");
    assert_eq!(incoming_parent.items[0].short_code, initiative_code);
    assert_eq!(incoming_parent.items[0].entity_type, "initiative");
    assert_eq!(incoming_parent.items[0].title, "Ship M2");
    let outgoing_blocks = rel_group(&body.outgoing, "blocks").expect("outgoing blocks group");
    assert_eq!(outgoing_blocks.items[0].short_code, t2_code);
    assert_eq!(
        outgoing_blocks.items[0].relationship_id, blocks_edge_id,
        "edge ids are attached for DELETE"
    );

    // The initiative sees the same edges from the other side, plus the
    // supports edge the document create wrote.
    let body = bob
        .relationships(EntityKind::Initiative, &initiative_code)
        .await
        .expect("initiative relationships");
    let outgoing_parent = rel_group(&body.outgoing, "parent").expect("outgoing parent group");
    assert_eq!(outgoing_parent.items[0].short_code, t1_code);
    let outgoing_supports = rel_group(&body.outgoing, "supports").expect("outgoing supports group");
    assert_eq!(outgoing_supports.items[0].short_code, doc_code);
    assert_eq!(outgoing_supports.items[0].entity_type, "document");

    // ==========================================================================
    // Children progress (KAIROS-T-0080): rollup over parent-edge children
    // ==========================================================================
    // The initiative parents exactly t1; the supports edge to the document
    // never counts. t1 sits in the entry column (not done), and the seeded
    // delivery board carries a done-flagged Completed column.
    let progress = bob
        .children_progress(EntityKind::Initiative, &initiative_code)
        .await
        .expect("initiative children progress");
    assert_eq!(progress.short_code, initiative_code);
    assert_eq!((progress.done, progress.total), (0, 1));
    assert!(
        progress.has_done_columns,
        "seeded Completed is done-flagged"
    );
    assert_eq!(progress.by_column.len(), 1);
    assert!(!progress.by_column[0].is_done);
    assert_eq!(progress.by_column[0].count, 1);

    {
        // The blocks edges roll up as board-card badge counts (KAIROS-T-0091):
        // t1 blocks t2; the initiative has no blocks edges, so no entry. Read
        // here, while both ends are open: the counts are of open edges only
        // (COLLIERY-T-0214), and t1 is about to be completed.
        let board = bob
            .board_items(&delivery_board.to_string(), &Default::default())
            .await
            .expect("delivery board items");
        let t1_counts = board
            .blocks_summary
            .get(&t1_code)
            .expect("t1 has a blocks entry");
        assert_eq!(
            (t1_counts.blocked_by, t1_counts.blocks),
            (0, 1),
            "{board:?}"
        );
        let t2_counts = board
            .blocks_summary
            .get(&t2_code)
            .expect("t2 has a blocks entry");
        assert_eq!(
            (t2_counts.blocked_by, t2_counts.blocks),
            (1, 0),
            "{board:?}"
        );
        assert!(
            !board.blocks_summary.contains_key(&initiative_code),
            "no blocks edges, no entry (and the initiative is off this board)"
        );
    }

    // Walk t1 to Completed (Backlog -> Todo -> Active -> Completed per the
    // seeded transitions); the rollup follows.
    let board = bob
        .get_board(&delivery_board.to_string())
        .await
        .expect("delivery board detail");
    let column_id_of = |name: &str| {
        board
            .columns
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("column {name} exists"))
            .id
            .clone()
    };
    // svc is the org admin — transition_items is not among alice's grants
    // in this fixture. KAIROS-T-0641: the initiative stays in Discovery.
    common::parent_gate_off(&svc, &delivery_board.to_string()).await;
    for column in ["Todo", "Active", "Completed"] {
        svc.transition_task(&t1_code, &column_id_of(column))
            .await
            .unwrap_or_else(|e| panic!("moving t1 to {column}: {e}"));
    }
    let progress = bob
        .children_progress(EntityKind::Initiative, &initiative_code)
        .await
        .expect("progress after completion");
    assert_eq!((progress.done, progress.total), (1, 1));
    assert!(progress.by_column[0].is_done, "the one bucket is Completed");

    // A leaf reports an empty rollup, not an error.
    let progress = bob
        .children_progress(EntityKind::Task, &t1_code)
        .await
        .expect("leaf children progress");
    assert_eq!((progress.done, progress.total), (0, 0));
    assert!(progress.by_column.is_empty());

    // Family/short-code mismatch -> 404, exactly like relationships.
    let err = rejection(
        bob.children_progress(EntityKind::Task, &initiative_code)
            .await,
    );
    assert!(matches!(err, Error::NotFound { .. }), "{err}");

    // ==========================================================================
    // Focal subgraph endpoint (KAIROS-T-0088): nodes + edges + depth
    // ==========================================================================
    // From t1 at default depth (2): the initiative parent (depth 1), the
    // blocked t2 (depth 1), and both edges among the visible set.
    let body = bob
        .get_item_graph(EntityKind::Task, &t1_code, None)
        .await
        .expect("t1 subgraph");
    assert_eq!(body.focus, t1_code);
    assert_eq!(body.depth, 2);
    let node = |code: &str| body.nodes.iter().find(|n| n.short_code == code);
    let focus = node(&t1_code).expect("focus present");
    assert_eq!((focus.depth, focus.entity_type.as_str()), (0, "task"));
    // Workflow status is the board COLUMN NAME (t1 was just completed).
    assert_eq!(focus.status, "Completed");
    assert_eq!(node(&initiative_code).expect("parent").depth, 1);
    assert_eq!(node(&t2_code).expect("blocked").depth, 1);
    let has_edge = |src: &str, tgt: &str, rel: &str| {
        let id_of = |code: &str| node(code).map(|n| n.id.clone()).unwrap_or_default();
        body.edges.iter().any(|e| {
            e.source_id == id_of(src) && e.target_id == id_of(tgt) && e.relationship == rel
        })
    };
    assert!(has_edge(&initiative_code, &t1_code, "parent"), "{body:?}");
    assert!(has_edge(&t1_code, &t2_code, "blocks"), "{body:?}");
    // degree powers the +N badge: t1 touches initiative + t2.
    assert_eq!(focus.degree, 2);

    // depth=1 bounds the walk; an oversized depth clamps (200 -> the cap)
    // rather than erroring.
    let near = bob
        .get_item_graph(EntityKind::Task, &t1_code, Some(1))
        .await
        .expect("depth 1");
    assert_eq!(near.depth, 1);
    assert!(near.nodes.len() >= 3, "focus + neighbors: {near:?}");
    let clamped = bob
        .get_item_graph(EntityKind::Task, &t1_code, Some(200))
        .await
        .expect("clamped depth");
    assert_eq!(clamped.depth, 10, "MAX_TRAVERSE_DEPTH cap");

    // Family mismatch and dead refs -> 404 like the sibling reads.
    let err = rejection(
        bob.get_item_graph(EntityKind::Task, &initiative_code, None)
            .await,
    );
    assert!(matches!(err, Error::NotFound { .. }), "{err}");

    // The board-card badge counts (KAIROS-T-0091) were read above, while
    // t1 was open. t1 now sits in Completed, and completed work does not
    // block (COLLIERY-T-0214): the edge t1 -> t2 is still drawn in the
    // graph above, and it adds to neither card's count.
    let board = bob
        .board_items(&delivery_board.to_string(), &Default::default())
        .await
        .expect("delivery board items");
    assert!(
        !board.blocks_summary.contains_key(&t1_code),
        "a card in a terminal column shows no `blocks` count: {board:?}"
    );
    assert!(
        !board.blocks_summary.contains_key(&t2_code),
        "its only blocker is completed, so nothing blocks t2: {board:?}"
    );
    assert!(
        !board.blocks_summary.contains_key(&initiative_code),
        "no blocks edges, no entry (and the initiative is off this board)"
    );

    // Family/short-code mismatch and unknown family -> 404. (The unknown
    // family is not expressible in the typed surface: raw probe.)
    let err = rejection(bob.relationships(EntityKind::Task, &initiative_code).await);
    assert!(matches!(err, Error::NotFound { .. }), "{err}");
    let (status, body) = bob
        .raw_request(
            Method::GET,
            &format!("/api/widgets/{t1_code}/relationships"),
            None,
        )
        .await
        .expect("raw unknown-family probe");
    assert_eq!(status, 404, "{body}");

    // DELETE: a member who can edit neither end (bob) is 403, by the link
    // rule (COLLIERY-T-0228); admin removes; edge disappears; repeat 404.
    let err = rejection(bob.delete_relationship(&blocks_edge_id).await);
    assert!(matches!(err, Error::Forbidden { .. }), "{err}");
    let body = svc
        .delete_relationship(&blocks_edge_id)
        .await
        .expect("deleting blocks edge");
    assert_eq!(body.id, blocks_edge_id);
    let body = bob
        .relationships(EntityKind::Task, &t1_code)
        .await
        .expect("t1 relationships after delete");
    assert!(
        rel_group(&body.outgoing, "blocks").is_none(),
        "blocks edge removed: {body:?}"
    );
    let err = rejection(svc.delete_relationship(&blocks_edge_id).await);
    assert!(matches!(err, Error::NotFound { .. }), "{err}");

    // ==========================================================================
    // Item metadata: A-0003 typed validation + A-0006 capability gating
    // ==========================================================================
    // Valid enum value (alice holds manage_tasks on the delivery board).
    let body = alice
        .update_metadata(
            EntityKind::Task,
            &t1_code,
            &metadata_patch("priority", Some("high")),
        )
        .await
        .expect("setting priority");
    let priority = metadata_value(&body, "priority").expect("priority value");
    assert_eq!(priority.value, "high");
    assert_eq!(priority.field_type, "enum");

    // Reads are open tenant-wide.
    let body = bob
        .metadata(EntityKind::Task, &t1_code)
        .await
        .expect("bob reads metadata");
    assert_eq!(
        metadata_value(&body, "priority")
            .expect("priority value")
            .value,
        "high"
    );

    // Enum membership rejection names the allowed values.
    let err = rejection(
        alice
            .update_metadata(
                EntityKind::Task,
                &t1_code,
                &metadata_patch("priority", Some("urgent")),
            )
            .await,
    );
    match &err {
        Error::Validation {
            status: 422,
            message,
            ..
        } => assert!(message.contains("low, medium, high, critical"), "{message}"),
        other => panic!("expected 422 Validation, got {other}"),
    }

    // Unknown definition slug -> 422.
    let err = rejection(
        alice
            .update_metadata(
                EntityKind::Task,
                &t1_code,
                &metadata_patch("no_such_field", Some("x")),
            )
            .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );

    // KAIROS-T-0078: entity-type scoping is enforced on the write path —
    // document_type is documents-only, so setting it on a TASK is 422
    // even with the capability in hand.
    let err = rejection(
        alice
            .update_metadata(
                EntityKind::Task,
                &t1_code,
                &metadata_patch("document_type", Some("prd")),
            )
            .await,
    );
    match &err {
        Error::Validation {
            status, message, ..
        } => {
            assert_eq!(*status, 422);
            assert!(
                message.contains("does not apply to an item of the type task"),
                "{message}"
            );
        }
        other => panic!("expected 422 Validation, got {other}"),
    }
    // …while the same write on a DOCUMENT is fine.
    alice
        .update_metadata(
            EntityKind::Document,
            &doc_code,
            &metadata_patch("document_type", Some("prd")),
        )
        .await
        .expect("document_type on a document is in scope");

    // The definitions catalog filters by entity type: tasks never see
    // document_type; documents do; complexity excludes initiatives.
    let for_tasks = bob
        .list_metadata_definitions_for(Pagination::default(), Some("task"))
        .await
        .expect("task catalog");
    let slugs: Vec<&str> = for_tasks.items.iter().map(|d| d.slug.as_str()).collect();
    assert!(slugs.contains(&"priority") && slugs.contains(&"complexity"));
    assert!(!slugs.contains(&"document_type"), "{slugs:?}");
    let for_initiatives = bob
        .list_metadata_definitions_for(Pagination::default(), Some("initiative"))
        .await
        .expect("initiative catalog");
    let slugs: Vec<&str> = for_initiatives
        .items
        .iter()
        .map(|d| d.slug.as_str())
        .collect();
    assert!(
        !slugs.contains(&"complexity"),
        "complexity excludes initiatives (native column): {slugs:?}"
    );
    let err = rejection(
        bob.list_metadata_definitions_for(Pagination::default(), Some("widget"))
            .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );

    // bob holds no capability on the delivery board -> 403 naming it.
    let err = rejection(
        bob.update_metadata(
            EntityKind::Task,
            &t1_code,
            &metadata_patch("priority", Some("low")),
        )
        .await,
    );
    match &err {
        Error::Forbidden { capability, .. } => {
            assert_eq!(capability.as_deref(), Some("manage_tasks"));
        }
        other => panic!("expected Forbidden, got {other}"),
    }

    // Documents gate via the parent's board (A-0006 inheritance).
    alice
        .update_metadata(
            EntityKind::Document,
            &doc_code,
            &metadata_patch("priority", Some("low")),
        )
        .await
        .expect("alice sets document metadata via inherited capability");
    let err = rejection(
        bob.update_metadata(
            EntityKind::Document,
            &doc_code,
            &metadata_patch("priority", Some("low")),
        )
        .await,
    );
    match &err {
        Error::Forbidden { capability, .. } => {
            assert_eq!(capability.as_deref(), Some("write_docs"));
        }
        other => panic!("expected Forbidden, got {other}"),
    }

    // ==========================================================================
    // Document lifecycle (KAIROS-T-0078): a typed column, not metadata
    // ==========================================================================
    // Born draft; free transitions; gated like every other document write
    // (a member of the owner team); never a version bump.
    let doc = alice
        .get_document(&doc_code)
        .await
        .expect("reading the document");
    assert_eq!(doc.lifecycle, "draft", "documents are born draft");
    let before_version = doc.version;
    let published = alice
        .set_document_lifecycle(&doc_code, "published")
        .await
        .expect("alice publishes");
    assert_eq!(published.lifecycle, "published");
    assert_eq!(
        published.version, before_version,
        "lifecycle never bumps the content version"
    );
    // Free transitions: straight back to draft is legal.
    let drafted = alice
        .set_document_lifecycle(&doc_code, "draft")
        .await
        .expect("free transition back to draft");
    assert_eq!(drafted.lifecycle, "draft");
    let err = rejection(bob.set_document_lifecycle(&doc_code, "published").await);
    match &err {
        Error::Forbidden { capability, .. } => {
            assert_eq!(capability.as_deref(), Some("write_docs"));
        }
        other => panic!("expected Forbidden, got {other}"),
    }
    let err = rejection(alice.set_document_lifecycle(&doc_code, "retired").await);
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );

    // ==========================================================================
    // Metadata definitions: CRUD, org-admin gating, in-use delete rejection
    // ==========================================================================
    // Non-admin cannot create definitions.
    let due_request = CreateMetadataDefinitionRequest {
        name: "Due Date".into(),
        slug: "due".into(),
        field_type: "date".into(),
        enum_options: vec![],
        entity_types: vec![],
    };
    let err = rejection(alice.create_metadata_definition(&due_request).await);
    assert!(matches!(err, Error::Forbidden { .. }), "{err}");

    // Admin creates a date definition; date values then parse-validate.
    let due_def = svc
        .create_metadata_definition(&due_request)
        .await
        .expect("creating due definition");
    let due_def_id = due_def.id.clone();
    let body = alice
        .update_metadata(
            EntityKind::Task,
            &t1_code,
            &metadata_patch("due", Some("2026-08-01")),
        )
        .await
        .expect("setting due date");
    assert_eq!(
        metadata_value(&body, "due").expect("due value").value,
        "2026-08-01"
    );
    let err = rejection(
        alice
            .update_metadata(
                EntityKind::Task,
                &t1_code,
                &metadata_patch("due", Some("next Tuesday")),
            )
            .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );

    // null clears a value.
    let body = alice
        .update_metadata(
            EntityKind::Task,
            &t1_code,
            &metadata_patch("priority", None),
        )
        .await
        .expect("clearing priority");
    assert!(
        metadata_value(&body, "priority").is_none(),
        "priority cleared: {body:?}"
    );

    // List (open read) carries the seeded defaults with ordered options.
    let body = bob
        .list_metadata_definitions(Pagination::default())
        .await
        .expect("listing definitions");
    let listed_priority = body
        .items
        .iter()
        .find(|item| item.slug == "priority")
        .expect("seeded priority definition");
    assert_eq!(listed_priority.field_type, "enum");
    assert!(listed_priority.is_system_default);
    assert_eq!(
        listed_priority.enum_options,
        ["low", "medium", "high", "critical"]
    );
    let document_type_def_id = body
        .items
        .iter()
        .find(|item| item.slug == "document_type")
        .map(|item| item.id.clone())
        .expect("seeded document_type definition");

    // Option rules: enum without options, non-enum with options, bad type.
    for bad in [
        CreateMetadataDefinitionRequest {
            name: "Sev".into(),
            slug: "sev".into(),
            field_type: "enum".into(),
            enum_options: vec![],
            entity_types: vec![],
        },
        CreateMetadataDefinitionRequest {
            name: "Repo".into(),
            slug: "repo2".into(),
            field_type: "string".into(),
            enum_options: vec!["x".into()],
            entity_types: vec![],
        },
        CreateMetadataDefinitionRequest {
            name: "Odd".into(),
            slug: "odd".into(),
            field_type: "blob".into(),
            enum_options: vec![],
            entity_types: vec![],
        },
    ] {
        let err = rejection(svc.create_metadata_definition(&bad).await);
        assert!(
            matches!(err, Error::Validation { status: 422, .. }),
            "{bad:?}: {err}"
        );
    }

    // Full definition lifecycle: create -> get -> patch -> delete.
    let color_def = svc
        .create_metadata_definition(&CreateMetadataDefinitionRequest {
            name: "Team Color".into(),
            slug: "team_color".into(),
            field_type: "enum".into(),
            enum_options: vec!["red".into(), "blue".into()],
            entity_types: vec![],
        })
        .await
        .expect("creating team_color definition");
    let color_def_id = color_def.id.clone();
    assert_eq!(color_def.enum_options, ["red", "blue"]);
    let body = bob
        .get_metadata_definition(&color_def_id)
        .await
        .expect("reading team_color definition");
    assert_eq!(body.slug, "team_color");
    // KAIROS-T-0644: each route of a definition takes its slug too.
    let by_slug = bob
        .get_metadata_definition("team_color")
        .await
        .expect("reading team_color by its slug");
    assert_eq!(by_slug.id, color_def_id);
    let err = rejection(bob.get_metadata_definition("no_such_definition").await);
    assert!(matches!(err, Error::NotFound { .. }), "{err}");
    assert!(err.to_string().contains("no_such_definition"), "{err}");
    let body = svc
        .update_metadata_definition(
            "team_color",
            &UpdateMetadataDefinitionRequest {
                name: Some("Team Colour".into()),
                slug: None,
                enum_options: Some(vec!["red".into(), "blue".into(), "green".into()]),
                entity_types: None,
            },
        )
        .await
        .expect("updating team_color definition");
    assert_eq!(body.name, "Team Colour");
    assert_eq!(body.enum_options, ["red", "blue", "green"]);
    svc.delete_metadata_definition("team_color")
        .await
        .expect("deleting team_color definition by its slug");
    let err = rejection(bob.get_metadata_definition(&color_def_id).await);
    assert!(matches!(err, Error::NotFound { .. }), "{err}");

    // In-use deletes are refused: `due` has an item value, `document_type`
    // is carried by the seeded templates. The refusal has to NAME what
    // blocks it (KAIROS-T-0162) — a bare count is a dead end, which is
    // what made KAIROS-T-0152 a trap.
    //
    // Stamp `due` on a second task and archive it first. Under ADR-20
    // rule 6 an archived carrier still counts, because rule 1 makes it
    // reachable again (KAIROS-T-0154) — so the refusal must say which of
    // the carriers is hidden by default, or the admin goes looking for a
    // card that no default listing shows.
    alice
        .update_metadata(
            EntityKind::Task,
            &t2_code,
            &metadata_patch("due", Some("2026-09-01")),
        )
        .await
        .expect("setting due date on the second task");
    svc.delete_task(&t2_code)
        .await
        .expect("archiving the second carrier");

    let err = rejection(svc.delete_metadata_definition(&due_def_id).await);
    match &err {
        Error::Conflict {
            code,
            message,
            details,
            ..
        } => {
            assert_eq!(code, "DEFINITION_IN_USE");
            // Archiving does not drop the value, so both carriers count.
            assert_eq!(details["item_values"], 2);
            assert!(
                message.contains(&t1_code) && message.contains(&format!("{t2_code} (archived)")),
                "refusal names both carriers, the archived one marked: {message}"
            );
            let carriers: BTreeMap<String, bool> = details["items"]
                .as_array()
                .expect("details.items")
                .iter()
                .map(|item| {
                    (
                        item["short_code"].as_str().expect("short_code").to_string(),
                        item["archived"].as_bool().expect("archived"),
                    )
                })
                .collect();
            assert_eq!(carriers.get(&t1_code), Some(&false), "{details}");
            assert_eq!(carriers.get(&t2_code), Some(&true), "{details}");
        }
        other => panic!("expected 409 DEFINITION_IN_USE, got {other}"),
    }
    // A template association is a blocker too, and gets named the same
    // way — by slug, since templates carry no short code.
    let err = rejection(svc.delete_metadata_definition(&document_type_def_id).await);
    match &err {
        Error::Conflict {
            code,
            message,
            details,
            ..
        } => {
            assert_eq!(code, "DEFINITION_IN_USE");
            let templates: Vec<&str> = details["templates"]
                .as_array()
                .expect("details.templates")
                .iter()
                .map(|slug| slug.as_str().expect("template slug"))
                .collect();
            assert!(
                templates.contains(&"prd"),
                "seeded templates named: {details}"
            );
            for slug in &templates {
                assert!(message.contains(slug), "{slug} named in: {message}");
            }
        }
        other => panic!("expected 409 DEFINITION_IN_USE, got {other}"),
    }

    // ==========================================================================
    // Templates: CRUD, org-admin gating, create-from-template still stamps
    // ==========================================================================
    // List (open) carries the seeded system templates.
    let body = bob
        .list_templates(Pagination::default())
        .await
        .expect("listing templates");
    let prd_id = body
        .items
        .iter()
        .find(|item| item.slug == "prd")
        .map(|item| item.id.clone())
        .expect("seeded prd template");

    // Detail = content + associated definitions with defaults/required.
    let prd = bob.get_template(&prd_id).await.expect("prd detail");
    // KAIROS-T-0644: each route of a template takes its slug too.
    let by_slug = bob.get_template("prd").await.expect("prd by its slug");
    assert_eq!(by_slug.id, prd_id);
    let err = rejection(bob.get_template("no-such-template").await);
    assert!(matches!(err, Error::NotFound { .. }), "{err}");
    assert!(err.to_string().contains("no-such-template"), "{err}");
    assert!(prd.content.contains("# "), "prd starter content: {prd:?}");
    let doc_type_field = prd
        .metadata
        .iter()
        .find(|field| field.slug == "document_type")
        .expect("prd carries document_type");
    assert_eq!(doc_type_field.default_value.as_deref(), Some("prd"));
    assert_eq!(doc_type_field.field_type, "enum");
    assert!(
        doc_type_field.enum_options.contains(&"prd".to_string()),
        "{prd:?}"
    );

    // Writes are org-admin only.
    let runbook_request = CreateTemplateRequest {
        name: "Runbook".into(),
        slug: "ops-runbook".into(),
        item_type: "document".into(),
        task_type: None,
        use_when: String::new(),
        content: "# Runbook\n".into(),
        metadata: vec![TemplateMetadataEntry {
            definition_slug: "priority".into(),
            default_value: Some("high".into()),
            required: true,
        }],
        // KAIROS-T-0729: typed sections, in the order sent.
        sections: vec![
            TemplateSection {
                heading: "Steps".into(),
                section_type: "plain".into(),
            },
            TemplateSection {
                heading: " Rollback ".into(),
                section_type: "free".into(),
            },
        ],
    };
    let err = rejection(alice.create_template(&runbook_request).await);
    assert!(matches!(err, Error::Forbidden { .. }), "{err}");
    let runbook = svc
        .create_template(&runbook_request)
        .await
        .expect("creating runbook template");
    let runbook_id = runbook.id.clone();
    assert_eq!(runbook.metadata[0].slug, "priority");
    assert_eq!(runbook.metadata[0].default_value.as_deref(), Some("high"));
    assert!(runbook.metadata[0].required);
    let sections = |detail: &kairos_client::types_meta::TemplateDetail| {
        detail
            .sections
            .iter()
            .map(|s| (s.heading.clone(), s.section_type.clone()))
            .collect::<Vec<_>>()
    };
    let expected = vec![
        ("Steps".to_string(), "plain".to_string()),
        ("Rollback".to_string(), "free".to_string()),
    ];
    assert_eq!(sections(&runbook), expected);
    let read = bob
        .get_template("ops-runbook")
        .await
        .expect("reading runbook template");
    assert_eq!(sections(&read), expected);

    // KAIROS-T-0729: an unknown section type is refused and named.
    let err = rejection(
        svc.create_template(&CreateTemplateRequest {
            name: "Bad".into(),
            slug: "bad-section".into(),
            item_type: "document".into(),
            task_type: None,
            use_when: String::new(),
            content: String::new(),
            metadata: Vec::new(),
            sections: vec![TemplateSection {
                heading: "Criteria".into(),
                section_type: "ace".into(),
            }],
        })
        .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );
    assert!(err.to_string().contains("\"ace\""), "{err}");
    assert!(
        matches!(&err, Error::Validation { field: Some(f), .. } if f == "sections[0].type"),
        "{err:?}"
    );
    let err = rejection(
        svc.create_template(&CreateTemplateRequest {
            name: "Bad".into(),
            slug: "bad-heading".into(),
            item_type: "document".into(),
            task_type: None,
            use_when: String::new(),
            content: String::new(),
            metadata: Vec::new(),
            sections: vec![TemplateSection {
                heading: "## Criteria".into(),
                section_type: "free".into(),
            }],
        })
        .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );

    // Invalid default value / unknown definition slug -> 422.
    let err = rejection(
        svc.create_template(&CreateTemplateRequest {
            name: "Bad".into(),
            slug: "bad-default".into(),
            item_type: "document".into(),
            task_type: None,
            use_when: String::new(),
            content: String::new(),
            metadata: vec![TemplateMetadataEntry {
                definition_slug: "priority".into(),
                default_value: Some("urgent".into()),
                required: false,
            }],
            sections: Vec::new(),
        })
        .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );
    let err = rejection(
        svc.create_template(&CreateTemplateRequest {
            name: "Bad".into(),
            slug: "bad-slug".into(),
            item_type: "document".into(),
            task_type: None,
            use_when: String::new(),
            content: String::new(),
            metadata: vec![TemplateMetadataEntry {
                definition_slug: "no_such_definition".into(),
                default_value: None,
                required: false,
            }],
            sections: Vec::new(),
        })
        .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );

    // Create-from-template still stamps content + metadata defaults
    // (KAIROS-A-0003 via the T-0018 document create).
    let stamped = alice
        .create_document(&CreateDocumentRequest {
            team: Some("writers".into()),
            organization: false,
            title: "Deploy runbook".into(),
            content: None,
            template_id: Some(runbook_id.clone()),
            parent_short_code: Some(initiative_code.clone()),
        })
        .await
        .expect("creating document from runbook template");
    assert_eq!(stamped.content, "# Runbook\n");
    let stamped_code = stamped.short_code.clone();
    let body = bob
        .metadata(EntityKind::Document, &stamped_code)
        .await
        .expect("stamped document metadata");
    assert_eq!(
        metadata_value(&body, "priority")
            .expect("stamped priority")
            .value,
        "high"
    );

    // PATCH updates content; the association list survives untouched.
    let body = svc
        .update_template(
            "ops-runbook",
            &UpdateTemplateRequest {
                name: None,
                slug: None,
                content: Some("# Runbook v2\n".into()),
                use_when: None,
                metadata: None,
                sections: None,
            },
        )
        .await
        .expect("updating runbook template");
    assert_eq!(body.content, "# Runbook v2\n");

    // KAIROS-T-0787: each template has an item type. The seeded document
    // templates are document templates; a document type is a template, so
    // there are many. A fixed type has one template (KAIROS-T-0790: the
    // defaults give each one): a second one is refused and the refusal names
    // the first.
    let listed = bob
        .list_templates(Pagination::default())
        .await
        .expect("listing templates");
    let of = |slug: &str| {
        listed
            .items
            .iter()
            .find(|t| t.slug == slug)
            .unwrap_or_else(|| panic!("the template {slug}: {listed:?}"))
    };
    assert_eq!(
        (of("prd").item_type.as_str(), of("prd").task_type.as_deref()),
        ("document", None)
    );
    assert_eq!(
        (of("bug").item_type.as_str(), of("bug").task_type.as_deref()),
        ("task", Some("bug"))
    );
    assert!(
        of("bug").use_when.starts_with("Use when "),
        "{:?}",
        of("bug")
    );
    let typed = |slug: &str, item_type: &str, task_type: Option<&str>| CreateTemplateRequest {
        name: slug.to_string(),
        slug: slug.to_string(),
        item_type: item_type.to_string(),
        task_type: task_type.map(str::to_string),
        use_when: format!("Use when you write a {slug}."),
        content: "## Why\n".into(),
        metadata: Vec::new(),
        sections: Vec::new(),
    };
    // KAIROS-T-0788: a create with no content writes the template of its
    // type as version 1; a create with content keeps that content; a type
    // with no template gets an empty body.
    let new_task = |task_type: &str, content: &str| CreateTaskRequest {
        board_id: Some(delivery_board.to_string()),
        repository: None,
        column_id: None,
        title: format!("A {task_type}"),
        content: content.into(),
        task_type: Some(task_type.into()),
        work_class: None,
        team_id: None,
        from_team: None,
        parent: None,
    };
    let default_bug = kairos_db::default_templates::DEFAULT_TEMPLATES
        .iter()
        .find(|t| t.slug == "bug")
        .expect("the default bug template")
        .content;
    let from_template = alice
        .create_task(&new_task("bug", ""))
        .await
        .expect("a bug with no content");
    assert_eq!(
        (from_template.content.as_str(), from_template.version),
        (default_bug, 1)
    );
    let written = alice
        .create_task(&new_task("bug", "## Steps\n1. Open it.\n"))
        .await
        .expect("a bug with content");
    assert_eq!(written.content, "## Steps\n1. Open it.\n");
    svc.delete_template("tech_debt")
        .await
        .expect("deleting the tech debt template");
    let plain = alice
        .create_task(&new_task("tech_debt", ""))
        .await
        .expect("a tech debt task: no template");
    assert_eq!(plain.content, "");

    // KAIROS-T-0796, KAIROS-T-0797, KAIROS-T-0798 (KAIROS-A-0089): a spike
    // is a task type with its own template. The template names the end of
    // the timebox as required, with no default: a create stamps no value,
    // and nothing refuses a spike with no date.
    let default_spike = kairos_db::default_templates::DEFAULT_TEMPLATES
        .iter()
        .find(|t| t.slug == "spike")
        .expect("the default spike template")
        .content;
    let spike = alice
        .create_task(&new_task("spike", ""))
        .await
        .expect("a spike with no repository");
    assert_eq!(
        (
            spike.content.as_str(),
            spike.version,
            spike.task_type.as_str(),
            spike.work_class.as_str()
        ),
        (default_spike, 1, "spike", "planned")
    );
    let spike_meta = alice
        .metadata(EntityKind::Task, &spike.short_code)
        .await
        .expect("the metadata of the spike");
    assert!(
        metadata_value(&spike_meta, "timebox_end").is_none(),
        "{spike_meta:?}"
    );
    let spike_meta = alice
        .update_metadata(
            EntityKind::Task,
            &spike.short_code,
            &metadata_patch("timebox_end", Some("2026-12-31")),
        )
        .await
        .expect("setting the end of the timebox");
    let timebox = metadata_value(&spike_meta, "timebox_end").expect("timebox_end value");
    assert_eq!(
        (timebox.value.as_str(), timebox.field_type.as_str()),
        ("2026-12-31", "date")
    );
    let err = rejection(
        alice
            .update_metadata(
                EntityKind::Task,
                &spike.short_code,
                &metadata_patch("timebox_end", Some("next week")),
            )
            .await,
    );
    assert!(
        matches!(err, Error::Validation { status: 422, .. }),
        "{err}"
    );
    // `initiative_kind` marks a research initiative, and no other item.
    let err = rejection(
        alice
            .update_metadata(
                EntityKind::Task,
                &spike.short_code,
                &metadata_patch("initiative_kind", Some("research")),
            )
            .await,
    );
    match &err {
        Error::Validation {
            status: 422,
            message,
            ..
        } => assert!(
            message.contains("does not apply to an item of the type task"),
            "{message}"
        ),
        other => panic!("expected 422 Validation, got {other}"),
    }
    let spike_meta = alice
        .update_metadata(
            EntityKind::Initiative,
            &initiative_code,
            &metadata_patch("initiative_kind", Some("research")),
        )
        .await
        .expect("marking a research initiative");
    assert_eq!(
        metadata_value(&spike_meta, "initiative_kind")
            .expect("initiative_kind value")
            .value,
        "research"
    );
    let spike_meta = alice
        .update_metadata(
            EntityKind::Initiative,
            &initiative_code,
            &metadata_patch("timebox_end", Some("2027-01-15")),
        )
        .await
        .expect("the timebox of a research initiative");
    assert!(
        metadata_value(&spike_meta, "timebox_end").is_some(),
        "{spike_meta:?}"
    );
    // An unknown task type is refused, and the refusal lists `spike`.
    let err = rejection(alice.create_task(&new_task("epic", "")).await);
    match &err {
        Error::Validation {
            status: 422,
            message,
            ..
        } => assert!(message.contains("spike"), "{message}"),
        other => panic!("expected 422 Validation, got {other}"),
    }
    // The three templates of research work, with their types.
    let research_listed = bob
        .list_templates(Pagination {
            limit: Some(100),
            ..Pagination::default()
        })
        .await
        .expect("listing templates");
    let typed_as = |slug: &str| {
        let template = research_listed
            .items
            .iter()
            .find(|t| t.slug == slug)
            .unwrap_or_else(|| panic!("the template {slug}"));
        assert!(template.use_when.starts_with("Use when "), "{template:?}");
        (template.item_type.clone(), template.task_type.clone())
    };
    assert_eq!(typed_as("spike"), ("task".into(), Some("spike".into())));
    assert_eq!(typed_as("research_brief"), ("document".into(), None));
    assert_eq!(typed_as("research_findings"), ("document".into(), None));
    let spike_template = bob.get_template("spike").await.expect("the spike template");
    let fields: Vec<(&str, Option<&str>, bool)> = spike_template
        .metadata
        .iter()
        .map(|f| (f.slug.as_str(), f.default_value.as_deref(), f.required))
        .collect();
    assert_eq!(fields, [("timebox_end", None, true)]);
    // A search finds the research initiatives by the mark.
    let found = bob
        .search(&SearchRequest {
            filter: Some(SearchFilter {
                entity_type: Some(vec!["initiative".into()]),
                metadata: Some(BTreeMap::from([(
                    "initiative_kind".to_string(),
                    "research".to_string(),
                )])),
                ..SearchFilter::default()
            }),
            ..SearchRequest::default()
        })
        .await
        .expect("searching by initiative_kind");
    let found_codes: Vec<&str> = found
        .results
        .initiatives
        .iter()
        .map(|i| i.short_code.as_str())
        .collect();
    assert_eq!(found_codes, [initiative_code.as_str()]);
    // A document from each research template has the text of the template.
    for slug in ["research_brief", "research_findings"] {
        let template = bob.get_template(slug).await.expect("a research template");
        let default_content = kairos_db::default_templates::DEFAULT_TEMPLATES
            .iter()
            .find(|t| t.slug == slug)
            .expect("the default template")
            .content;
        let document = alice
            .create_document(&CreateDocumentRequest {
                team: Some("writers".into()),
                organization: false,
                title: format!("A {slug}"),
                content: None,
                template_id: Some(template.id.clone()),
                parent_short_code: Some(spike.short_code.clone()),
            })
            .await
            .unwrap_or_else(|e| panic!("a document from {slug}: {e}"));
        assert_eq!(document.content, default_content, "{slug}");
        if slug == "research_findings" {
            // The links of a spike (the skill `spike`): open research
            // blocks the work that waits; after an answer, the findings
            // document informs an initiative. A task informs a task only.
            let link = |source: &str, relationship: &str, target: &str| CreateRelationshipRequest {
                source_short_code: source.to_string(),
                target_short_code: target.to_string(),
                relationship: relationship.to_string(),
            };
            alice
                .create_relationship(&link(&spike.short_code, "blocks", &initiative_code))
                .await
                .expect("a spike blocks an initiative");
            alice
                .create_relationship(&link(&document.short_code, "informs", &initiative_code))
                .await
                .expect("the findings inform the initiative");
            let err = rejection(
                alice
                    .create_relationship(&link(&spike.short_code, "informs", &initiative_code))
                    .await,
            );
            assert!(
                err.to_string().contains("RELATIONSHIP_RULE"),
                "a spike does not inform an initiative: {err}"
            );
        }
    }
    let err = rejection(
        svc.create_template(&typed("bug-two", "task", Some("bug")))
            .await,
    );
    assert!(
        matches!(&err, Error::Validation { status: 422, field: Some(f), .. } if f == "item_type"),
        "{err:?}"
    );
    assert!(err.to_string().contains("\"bug\""), "{err}");
    let err = rejection(
        svc.create_template(&typed("initiative-two", "initiative", None))
            .await,
    );
    assert!(err.to_string().contains("\"initiative\""), "{err}");
    // After a delete, the type takes a new template.
    svc.delete_template("support")
        .await
        .expect("deleting the support template");
    let support = svc
        .create_template(&typed("support-ticket", "task", Some("support")))
        .await
        .expect("a new support template");
    assert_eq!(
        (support.item_type.as_str(), support.task_type.as_deref()),
        ("task", Some("support"))
    );
    assert_eq!(support.use_when, "Use when you write a support-ticket.");
    // A task template needs a task type; no other template has one; the
    // item type is one of the five.
    for (request, field) in [
        (typed("no-task-type", "task", None), "task_type"),
        (typed("adr-with-task", "adr", Some("bug")), "task_type"),
        (typed("odd-task-type", "task", Some("chore")), "task_type"),
        (typed("odd-type", "epic", None), "item_type"),
    ] {
        let err = rejection(svc.create_template(&request).await);
        assert!(
            matches!(&err, Error::Validation { status: 422, field: Some(f), .. } if f == field),
            "{}: {err:?}",
            request.slug
        );
    }
    // Many document templates are allowed.
    svc.create_template(&typed("design-doc", "document", None))
        .await
        .expect("a second document template");
    // `use_when` changes with PATCH; the type stays.
    let changed = svc
        .update_template(
            "bug",
            &UpdateTemplateRequest {
                name: None,
                slug: None,
                content: None,
                use_when: Some("Use when something does not work as it should.".into()),
                metadata: None,
                sections: None,
            },
        )
        .await
        .expect("changing use_when");
    assert_eq!(
        changed.use_when,
        "Use when something does not work as it should."
    );
    assert_eq!(changed.task_type.as_deref(), Some("bug"));
    assert_eq!(body.metadata[0].slug, "priority");
    assert_eq!(sections(&body), expected, "sections: None keeps the list");

    // KAIROS-T-0729: `sections` replaces the list.
    let body = svc
        .update_template(
            "ops-runbook",
            &UpdateTemplateRequest {
                name: None,
                slug: None,
                content: None,
                use_when: None,
                metadata: None,
                sections: Some(vec![TemplateSection {
                    heading: "Checks".into(),
                    section_type: "free".into(),
                }]),
            },
        )
        .await
        .expect("replacing the runbook sections");
    assert_eq!(
        sections(&body),
        vec![("Checks".to_string(), "free".to_string())]
    );

    // DELETE is a hard delete; stamped documents keep their content and
    // metadata, template_id goes NULL (DDL SET NULL).
    svc.delete_template("ops-runbook")
        .await
        .expect("deleting runbook template by its slug");
    let err = rejection(bob.get_template(&runbook_id).await);
    assert!(matches!(err, Error::NotFound { .. }), "{err}");
    let body = bob
        .get_document(&stamped_code)
        .await
        .expect("stamped document survives template delete");
    assert_eq!(body.template_id, None);
    assert_eq!(body.content, "# Runbook\n");

    // ==========================================================================
    // Content history: version list + specific snapshots (A-0004)
    // ==========================================================================
    alice
        .update_task(
            &t1_code,
            &UpdateContentRequest {
                title: Some("Wire endpoints v2".into()),
                content: "c2".into(),
                version: 1,
            },
        )
        .await
        .expect("edit v1 -> v2");
    let body = alice
        .update_task(
            &t1_code,
            &UpdateContentRequest {
                title: None,
                content: "c3".into(),
                version: 2,
            },
        )
        .await
        .expect("edit v2 -> v3");
    assert_eq!(body.version, 3);

    // Version list: newest first, includes the v1 create baseline.
    let body = bob
        .history(EntityKind::Task, &t1_code, None, None)
        .await
        .expect("history list");
    assert_eq!(body.total, 3);
    let versions: Vec<i32> = body.items.iter().map(|item| item.version).collect();
    assert_eq!(versions, vec![3, 2, 1]);
    assert_eq!(body.items[0].edited_by, alice_id.to_string());
    assert!(!body.items[0].edited_at.is_empty(), "{body:?}");

    // Pagination.
    let body = bob
        .history(EntityKind::Task, &t1_code, Some(1), Some(1))
        .await
        .expect("history page");
    assert_eq!(body.total, 3);
    assert_eq!(body.limit, 1);
    assert_eq!(body.offset, 1);
    assert_eq!(body.items[0].version, 2);

    // Specific version -> full snapshot.
    let body = bob
        .history_snapshot(EntityKind::Task, &t1_code, 2)
        .await
        .expect("v2 snapshot");
    assert_eq!(body.version, 2);
    assert_eq!(body.title, "Wire endpoints v2");
    assert_eq!(body.content, "c2");

    // Unknown version / unknown short code -> 404.
    let err = rejection(bob.history_snapshot(EntityKind::Task, &t1_code, 99).await);
    assert!(matches!(err, Error::NotFound { .. }), "{err}");
    let err = rejection(
        bob.history(EntityKind::Task, "ACME-T-9999", None, None)
            .await,
    );
    assert!(matches!(err, Error::NotFound { .. }), "{err}");

    // KAIROS-T-0651: a long text makes diff rows. v4 is a full row (the
    // diff from "c3" is not smaller), v5 and v6 are diffs from v4. The
    // snapshot of each gives the full text, in the same shape.
    let long_text = |v: i32| -> String {
        (0..40)
            .map(|i| {
                if i == v {
                    format!("Line {i}: changed in v{v}.\n")
                } else {
                    format!("Line {i}: the text of the task, with some words.\n")
                }
            })
            .collect()
    };
    for v in 4..=6 {
        alice
            .update_task(
                &t1_code,
                &UpdateContentRequest {
                    title: None,
                    content: long_text(v),
                    version: v - 1,
                },
            )
            .await
            .unwrap_or_else(|e| panic!("edit to v{v}: {e}"));
    }
    sql_query("SET search_path TO org_acme, public")
        .execute(&mut conn)
        .expect("pinning search_path");
    let forms: Vec<(i32, Option<i32>)> = kairos_db::schema::item_history::table
        .inner_join(
            kairos_db::schema::tasks::table
                .on(kairos_db::schema::tasks::id.eq(kairos_db::schema::item_history::item_id)),
        )
        .filter(kairos_db::schema::tasks::short_code.eq(&t1_code))
        .filter(kairos_db::schema::item_history::version.ge(4))
        .order(kairos_db::schema::item_history::version.asc())
        .select((
            kairos_db::schema::item_history::version,
            kairos_db::schema::item_history::base_version,
        ))
        .load(&mut conn)
        .expect("loading the history forms");
    sql_query("SET search_path TO DEFAULT")
        .execute(&mut conn)
        .expect("resetting search_path");
    assert_eq!(forms, vec![(4, None), (5, Some(4)), (6, Some(4))]);
    for v in 4..=6 {
        let body = bob
            .history_snapshot(EntityKind::Task, &t1_code, v)
            .await
            .unwrap_or_else(|e| panic!("v{v} snapshot: {e}"));
        assert_eq!(body.version, v);
        assert_eq!(body.title, "Wire endpoints v2");
        assert_eq!(body.content, long_text(v), "the text of v{v}");
    }

    // ==========================================================================
    // Activity log: combinable filters + pagination (S-0005)
    // ==========================================================================
    // entity_id: the task's create row plus the three children-progress
    // walk transitions above (content edits go to item_history). Metadata
    // writes are unversioned (A-0004), but each changed value writes one
    // `update` row (KAIROS-T-0557): priority set, due set, priority
    // cleared. Newest first.
    let body = bob
        .activity(&ActivityQuery {
            entity_id: Some(t1_id.clone()),
            ..ActivityQuery::default()
        })
        .await
        .expect("entity_id filter");
    // KAIROS-T-0359: the move into Active claims the task and the move out
    // of it releases the claim, so the walk adds a claim and a release row.
    // KAIROS-T-0638: t1 is the source of the blocks edge to t2, so the add
    // and the remove of that edge are rows of t1 too. KAIROS-T-0557: each
    // changed metadata value writes one `update` row: priority set, due
    // set, priority cleared.
    assert_eq!(body.total, 11, "{body:?}");
    let metadata: Vec<&str> = body
        .items
        .iter()
        .filter(|i| i.details.starts_with("metadata:"))
        .map(|i| i.details.as_str())
        .collect();
    assert_eq!(
        metadata,
        [
            "metadata:priority=",
            "metadata:due=2026-08-01",
            "metadata:priority=high"
        ],
        "{body:?}"
    );
    let rest: Vec<_> = body
        .items
        .iter()
        .filter(|i| !i.details.starts_with("metadata:"))
        .collect();
    let actions: Vec<&str> = rest.iter().map(|i| i.action.as_str()).collect();
    assert_eq!(actions[0], "relationship_remove", "{body:?}");
    assert_eq!(actions[6..], ["relationship_add", "create"], "{body:?}");
    // A claim and its transition share one time, so their order is free.
    let mut walk = actions[1..6].to_vec();
    walk.sort_unstable();
    assert_eq!(
        walk,
        ["claim", "release", "transition", "transition", "transition"],
        "{body:?}"
    );
    assert_eq!(rest[7].entity_type.as_deref(), Some("task"));

    // action filter: the blocks link (svc), and the parent link, the
    // informs link (COLLIERY-T-0228: a member writes it now) and the two
    // document supports edges (alice) are relationship_add rows. Each names
    // the source of its edge (KAIROS-T-0638).
    let body = bob
        .activity(&ActivityQuery {
            action: Some("relationship_add".into()),
            ..ActivityQuery::default()
        })
        .await
        .expect("action filter");
    // And 4 for research work (KAIROS-T-0798): the supports edges of the
    // two research documents, and the blocks and informs links of a spike.
    assert_eq!(body.total, 9, "{body:?}");
    assert!(
        body.items
            .iter()
            .all(|item| item.entity_id.is_some() && item.details.starts_with("relationship:")),
        "{body:?}"
    );

    // Combined actor + action filters.
    let body = bob
        .activity(&ActivityQuery {
            action: Some("relationship_add".into()),
            actor_id: Some(svc_id.to_string()),
            ..ActivityQuery::default()
        })
        .await
        .expect("combined filters");
    assert_eq!(
        body.total, 1,
        "svc linked blocks (alice linked parent, KAIROS-T-0111): {body:?}"
    );
    let body = bob
        .activity(&ActivityQuery {
            action: Some("relationship_add".into()),
            actor_id: Some(alice_id.to_string()),
            ..ActivityQuery::default()
        })
        .await
        .expect("combined filters, alice");
    assert_eq!(
        body.total, 8,
        "alice: two document supports edges + the parent edge + the informs edge, \
         and 4 for research work (KAIROS-T-0798): {body:?}"
    );
    let body = bob
        .activity(&ActivityQuery {
            action: Some("relationship_remove".into()),
            actor_id: Some(alice_id.to_string()),
            ..ActivityQuery::default()
        })
        .await
        .expect("combined filters, empty");
    assert_eq!(body.total, 0, "alice removed nothing: {body:?}");
    let body = bob
        .activity(&ActivityQuery {
            action: Some("relationship_remove".into()),
            actor_id: Some(svc_id.to_string()),
            ..ActivityQuery::default()
        })
        .await
        .expect("combined filters, one row");
    assert_eq!(body.total, 1, "{body:?}");

    // since: the far future filters everything out; the epoch nothing.
    let body = bob
        .activity(&ActivityQuery {
            since: Some("2999-01-01T00:00:00Z".into()),
            ..ActivityQuery::default()
        })
        .await
        .expect("far-future since");
    assert_eq!(body.total, 0);
    let body = bob
        .activity(&ActivityQuery {
            since: Some("1970-01-01T00:00:00Z".into()),
            limit: Some(2),
            ..ActivityQuery::default()
        })
        .await
        .expect("epoch since with limit");
    assert!(body.total > 2, "{body:?}");
    assert_eq!(body.items.len(), 2);
    assert_eq!(body.limit, 2);

    // Malformed filter values -> 422 VALIDATION.
    for query in [
        ActivityQuery {
            since: Some("yesterday".into()),
            ..ActivityQuery::default()
        },
        ActivityQuery {
            action: Some("frobnicate".into()),
            ..ActivityQuery::default()
        },
        ActivityQuery {
            entity_id: Some("not-a-uuid".into()),
            ..ActivityQuery::default()
        },
        ActivityQuery {
            actor_id: Some("not-a-uuid".into()),
            ..ActivityQuery::default()
        },
    ] {
        let err = rejection(bob.activity(&query).await);
        assert!(
            matches!(err, Error::Validation { status: 422, .. }),
            "{query:?}: {err}"
        );
    }

    // --- teardown -------------------------------------------------------------
    drop(conn);
    drop(pool);
    drop_scratch_db(&mut admin_conn, SCRATCH_DB);
}
