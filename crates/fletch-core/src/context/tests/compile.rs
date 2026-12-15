use super::*;
use crate::context::fixtures::*;

fn ids<'a>(v: impl IntoIterator<Item = &'a Assertion>) -> Vec<&'a str> {
    v.into_iter().map(|a| a.id.as_str()).collect()
}

fn reasons(bundle: &Bundle) -> Vec<(&str, EntryReason)> {
    bundle
        .entities
        .iter()
        .map(|b| (b.entity.id.as_str(), b.reason))
        .collect()
}

#[test]
fn heads_are_the_live_end_of_each_chain() {
    let g = chain();
    assert_eq!(ids(heads_about(&g, "f1")), ["a3"]);
    assert_eq!(current_heads(&g).len(), 1);
}

#[test]
fn a_live_successor_further_down_still_replaces() {
    // Retracting the middle link does not resurrect the first: the chain
    // ends in a live assertion, and that is what stands.
    let mut g = chain();
    g.assertions[1].status = AssertionStatus::Retracted;
    assert_eq!(ids(heads_about(&g, "f1")), ["a3"]);
    assert!(!is_current(&g, &g.assertions[0]));
}

#[test]
fn heads_skip_retracted_abandoned_and_other_entities() {
    let mut g = chain();
    for a in &mut g.assertions {
        a.status = AssertionStatus::Retracted;
    }
    assert!(heads_about(&g, "f1").is_empty());
    g.assertions[2].status = AssertionStatus::Abandoned;
    assert!(heads_about(&g, "f1").is_empty());
    g.assertions[2].status = AssertionStatus::Provisional;
    assert_eq!(ids(heads_about(&g, "f1")), ["a3"]);
    assert!(heads_about(&g, "f2").is_empty());
}

#[test]
fn a_dead_superseder_replaces_nothing() {
    // An abandoned branch's rewrite (or a retracted one) must not erase the
    // head it rewrote.
    let mut g = chain();
    g.assertions[2].status = AssertionStatus::Abandoned;
    assert_eq!(ids(heads_about(&g, "f1")), ["a2"]);
    g.assertions[2].status = AssertionStatus::Retracted;
    assert_eq!(ids(heads_about(&g, "f1")), ["a2"]);
}

#[test]
fn history_is_newest_predecessor_first() {
    let g = chain();
    assert_eq!(ids(history(&g, "a3")), ["a2", "a1"]);
    assert_eq!(ids(history(&g, "a2")), ["a1"]);
    assert!(history(&g, "a1").is_empty());
}

fn town() -> Graph {
    let mut archived = feature("f9", "old");
    archived.status = EntityStatus::Archived;
    graph(
        vec![
            vision("v"),
            feature("f1", "auth"),
            feature("f2", "billing"),
            entity("m1", "db", EntityKind::Module),
            archived,
        ],
        vec![
            assertion("d1", &["f1"], "Use sessions"),
            assertion("d2", &["m1"], "Use Postgres"),
            assertion("d3", &["f2"], "Stripe"),
            // About two entities, so the map meets it twice and must count it once.
            detail("d4", &["m1", "f2"], "Pool size is 8"),
        ],
        vec![
            link("f1", "m1", Rel::DependsOn),
            link("f2", "v", Rel::Serves),
        ],
    )
}

fn detail(id: &str, about: &[&str], statement: &str) -> Assertion {
    let mut a = assertion(id, about, statement);
    a.domain = Domain::Implementation;
    a
}

#[test]
fn empty_query_is_the_map() {
    let b = compile(&town(), &CompileQuery::default(), None);
    assert_eq!(b.vision.as_ref().map(|v| v.id.as_str()), Some("v"));
    let mut got = reasons(&b);
    got.sort_by_key(|(id, _)| *id);
    assert_eq!(
        got,
        [
            ("f1", EntryReason::Named),
            ("f2", EntryReason::Named),
            ("m1", EntryReason::Named),
            ("v", EntryReason::Vision),
        ]
    );
    let mut served: Vec<&str> = b
        .assertions
        .iter()
        .map(|a| a.assertion.id.as_str())
        .collect();
    served.sort();
    assert_eq!(served, ["d1", "d2", "d3"], "the map carries no detail");
    assert!(b.misses.is_empty());
    assert_eq!(
        b.warnings,
        ["1 implementation-level record(s) not in the map; name entities or paths to read them"]
    );
}

#[test]
fn implementation_detail_rides_only_with_a_targeted_entity() {
    let mut g = town();
    g.entities[3].paths = vec!["src/db".into()];
    let served = |q: CompileQuery| -> Vec<String> {
        compile(&g, &q, None)
            .assertions
            .iter()
            .map(|a| a.assertion.id.clone())
            .collect()
    };
    // Named.
    assert_eq!(
        served(CompileQuery {
            entities: vec!["db".into()],
            ..Default::default()
        }),
        ["d2", "d4", "d1"]
    );
    // Under a path.
    assert_eq!(
        served(CompileQuery {
            paths: vec!["src/db/pool.rs".into()],
            ..Default::default()
        }),
        ["d2", "d4", "d1"]
    );
    // Matched by text.
    assert_eq!(
        served(CompileQuery {
            query: Some("postgres".into()),
            ..Default::default()
        }),
        ["d2", "d4", "d1"]
    );
    // A neighbour pulled in by the hop carries no detail.
    assert_eq!(
        served(CompileQuery {
            entities: vec!["auth".into()],
            ..Default::default()
        }),
        ["d1", "d2"]
    );
}

#[test]
fn named_entry_pulls_one_hop_and_records_misses() {
    let q = CompileQuery {
        entities: vec!["auth".into(), "nothing".into()],
        ..Default::default()
    };
    let b = compile(&town(), &q, None);
    assert_eq!(
        reasons(&b),
        [
            ("v", EntryReason::Vision),
            ("f1", EntryReason::Named),
            ("m1", EntryReason::Neighbour)
        ]
    );
    assert_eq!(b.entities[1].relations.len(), 1);
    assert_eq!(ids(b.assertions.iter().map(|a| &a.assertion)), ["d1", "d2"]);
    assert_eq!(b.misses, ["nothing"]);
    assert_eq!(b.warnings, ["No context recorded for: nothing"]);
}

#[test]
fn text_query_scores_entities_and_statements() {
    let q = CompileQuery {
        query: Some("postgres".into()),
        ..Default::default()
    };
    let b = compile(&town(), &q, None);
    assert_eq!(
        reasons(&b),
        [
            ("v", EntryReason::Vision),
            ("m1", EntryReason::Query),
            ("f1", EntryReason::Neighbour)
        ]
    );
}

#[test]
fn paths_anchor_entities_and_assertions() {
    let mut g = town();
    g.entities[2].paths = vec!["src/billing/".into()];
    g.assertions[1].paths = vec!["./src/db/schema.rs".into()];
    let q = CompileQuery {
        paths: vec!["src/billing/stripe.rs".into(), "src/db".into()],
        ..Default::default()
    };
    let b = compile(&g, &q, None);
    let mut got = reasons(&b);
    got.sort_by_key(|(id, _)| *id);
    assert_eq!(
        got,
        [
            ("f1", EntryReason::Neighbour),
            ("f2", EntryReason::Path),
            ("m1", EntryReason::Path),
            ("v", EntryReason::Vision)
        ]
    );
}

#[test]
fn flags_and_warnings_for_provisional_and_contradicted() {
    let mut g = town();
    g.assertions[0].status = AssertionStatus::Provisional;
    g.assertions[1].contradicts = vec!["d1".into()];
    let q = CompileQuery {
        entities: vec!["auth".into()],
        ..Default::default()
    };
    let b = compile(&g, &q, None);
    let d1 = &b.assertions[0];
    let d2 = &b.assertions[1];
    assert!(d1.flags.provisional && !d2.flags.provisional);
    assert_eq!(d1.flags.contradicted_by, ["d2"]);
    assert_eq!(d2.flags.contradicted_by, ["d1"]);
    assert_eq!(b.contradictions.len(), 1);
    assert_eq!(
        b.warnings,
        [
            "Unresolved: Use sessions vs Use Postgres",
            "1 decision(s) are provisional: recorded from a branch that has not merged",
        ]
    );
}

#[test]
fn history_attached_only_on_request() {
    let g = chain();
    let q = CompileQuery {
        entities: vec!["auth".into()],
        ..Default::default()
    };
    let b = compile(&g, &q, None);
    assert!(b.assertions[0].flags.has_history && b.assertions[0].history.is_empty());
    let b = compile(
        &g,
        &CompileQuery {
            include_history: true,
            ..q
        },
        None,
    );
    assert_eq!(ids(&b.assertions[0].history), ["a2", "a1"]);
}

#[test]
fn budget_drops_lowest_tier_first_and_never_the_vision() {
    let g = town();
    let q = CompileQuery {
        entities: vec!["auth".into()],
        ..Default::default()
    };
    let full = render_markdown(&compile(&g, &q, None)).len();
    let q = CompileQuery {
        budget_chars: full - 1,
        ..q
    };
    let b = compile(&g, &q, None);
    assert_eq!(b.truncated, ["m1"]);
    assert_eq!(
        reasons(&b),
        [("v", EntryReason::Vision), ("f1", EntryReason::Named)]
    );
    assert!(b.warnings.iter().any(|w| w.starts_with("Truncated")));

    let b = compile(
        &g,
        &CompileQuery {
            budget_chars: 1,
            ..q
        },
        None,
    );
    assert_eq!(b.truncated, ["m1", "f1"]);
    assert_eq!(reasons(&b), [("v", EntryReason::Vision)]);
    assert!(b.vision.is_some());
}

fn constraint(id: &str, about: &[&str], statement: &str, domain: Domain) -> Assertion {
    let mut a = assertion(id, about, statement);
    a.kind = AssertionKind::Constraint;
    a.domain = domain;
    a
}

/// A vision, constraints of every shape that should and should not reach the
/// overview, `modules` modules with long summaries and a path each, and a
/// feature the extractor minted.
fn project(modules: usize) -> Graph {
    let mut entities = vec![vision("v"), feature("f1", "billing")];
    for i in 0..modules {
        let mut m = entity(
            &format!("m{i}"),
            &format!("module-{i:02}"),
            EntityKind::Module,
        );
        m.summary = "x".repeat(300);
        m.paths = vec![format!("src/module_{i}"), "elsewhere".into()];
        entities.push(m);
    }
    let mut minted = feature("f9", "minted");
    minted.author = Author::extractor("ws", "claude");
    entities.push(minted);

    let mut rejected = constraint("c4", &["f1"], "Rejected constraint", Domain::Business);
    rejected.stance = Stance::Rejected;
    let mut replaced = constraint("c5", &["f1"], "Replaced constraint", Domain::Business);
    replaced.superseded_by = Some("c2".into());
    let mut c2 = constraint("c2", &["f1"], "Prices are in cents", Domain::Business);
    c2.supersedes = Some(Supersede {
        id: "c5".into(),
        reasoning: "floats".into(),
    });
    c2.rationale = "r".repeat(900);
    graph(
        entities,
        vec![
            constraint(
                "c1",
                &["m0"],
                "Payments never touch the main DB",
                Domain::Architectural,
            ),
            c2,
            constraint("c3", &["f1"], "Use tabs", Domain::Implementation),
            rejected,
            replaced,
            assertion("d1", &["m0"], "A decision is charter too"),
        ],
        Vec::new(),
    )
}

#[test]
fn the_overview_is_vision_charter_modules_then_the_index() {
    let b = overview(&project(2), 0);
    assert!(b.overview);
    assert_eq!(b.vision.as_ref().map(|v| v.id.as_str()), Some("v"));
    let mut served = ids(b.assertions.iter().map(|a| &a.assertion));
    served.sort();
    assert_eq!(
        served,
        ["c1", "c2", "c4", "d1"],
        "every current business or architectural assertion, rejected included; not the implementation one, not the replaced one"
    );
    assert!(b.entities.iter().all(|e| e.entity.id != "f9"));

    let md = render_markdown(&b);
    let order = [
        "## Vision\nShip the thing\n",
        "## Decisions",
        "### Architectural\n- [adopted] A decision is charter too (about: `module-00`) (id: d1)\n",
        "## Constraints",
        "### Business\n- [adopted] Prices are in cents (about: `billing`) (id: c2)\n- [rejected] Rejected constraint (about: `billing`) (id: c4)\n",
        "### Architectural\n- [adopted] Payments never touch the main DB (about: `module-00`) (id: c1)\n",
        "## Modules\n- `module-",
        "## Index\n**Features:** billing (\"billing\")\n",
    ];
    let positions: Vec<usize> = order
        .iter()
        .map(|n| {
            md.find(n)
                .unwrap_or_else(|| panic!("missing {n:?} in:\n{md}"))
        })
        .collect();
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "{md}");
    assert!(
        md.contains(&format!(
            "- `module-00` — {}… (`src/module_0`)\n",
            "x".repeat(140)
        )),
        "{md}"
    );
    assert!(!md.contains("minted") && !md.contains("Warnings"), "{md}");
    assert!(
        !md.contains(&"r".repeat(10)),
        "the charter stays thin: {md}"
    );
}

#[test]
fn the_charter_keeps_two_lines_per_entity() {
    let mut assertions: Vec<Assertion> = (1..=3)
        .map(|i| {
            let mut a = assertion(&format!("d{i}"), &["f1"], &format!("Decision {i}"));
            a.recorded_at = i;
            a
        })
        .collect();
    let mut rejected = assertion("r1", &["m1"], "Not this way");
    rejected.stance = Stance::Rejected;
    rejected.domain = Domain::Business;
    let mut detail = assertion("i1", &["m1"], "A detail");
    detail.domain = Domain::Implementation;
    // A shared line ranked first counts for both entities; one ranked after
    // `f1` is full is out, however much room `m1` has: the cap is hard.
    let mut early_shared = assertion("es", &["f1", "m1"], "About both, first");
    early_shared.recorded_at = 10;
    let late_shared = assertion("s1", &["f1", "m1"], "About both, last");
    assertions.extend([rejected, detail, early_shared, late_shared]);
    let g = graph(
        vec![
            vision("v"),
            feature("f1", "billing"),
            entity("m1", "db", EntityKind::Module),
        ],
        assertions,
        Vec::new(),
    );
    let b = overview(&g, 0);
    assert_eq!(
        ids(b.assertions.iter().map(|a| &a.assertion)),
        ["es", "d3", "r1"]
    );
    assert!(b.truncated.is_empty(), "the cap is not a truncation");
}

#[test]
fn the_overview_drops_entities_before_the_charter_and_never_the_vision() {
    let g = project(40);
    let b = overview(&g, 0);
    let md = render_markdown(&b);
    assert!(
        md.len() <= OVERVIEW_BUDGET_CHARS,
        "{} chars:\n{md}",
        md.len()
    );
    assert!(!b.truncated.is_empty());
    assert!(md.contains("## Vision\nShip the thing"), "{md}");
    assert!(md.contains("Payments never touch the main DB"), "{md}");
    assert!(md.contains("Prices are in cents"), "{md}");
    assert!(md.contains("Truncated to fit the budget"), "{md}");
    assert!(!md.contains("decisions not shown"), "{md}");

    // A budget nothing fits keeps only the vision.
    let b = overview(&g, 1);
    assert!(b.vision.is_some());
    assert!(b.assertions.is_empty());
    assert_eq!(&b.truncated[b.truncated.len() - 2..], ["c2", "c1"]);
    assert_eq!(
        reasons(&b),
        [("v", EntryReason::Vision)],
        "every other entity dropped"
    );
}

#[test]
fn the_overview_sheds_low_ranked_charter_lines_to_meet_its_budget() {
    let mut entities = vec![vision("v")];
    let mut assertions = Vec::new();
    for i in 0..300 {
        entities.push(feature(&format!("f{i:03}"), &format!("feature-{i:03}")));
        let mut c = constraint(
            &format!("c{i:03}"),
            &[&format!("f{i:03}")],
            &format!("Constraint number {i} holds"),
            Domain::Architectural,
        );
        c.recorded_at = i;
        assertions.push(c);
    }
    let g = graph(entities, assertions, Vec::new());
    let b = overview(&g, 0);
    let md = render_markdown(&b);
    assert!(
        md.len() <= OVERVIEW_BUDGET_CHARS,
        "{} chars:\n{md}",
        md.len()
    );
    assert!(md.contains("## Vision\nShip the thing"), "{md}");
    let shown = b.assertions.len();
    assert!(shown > 0 && shown < 300, "{shown} shown");
    assert_eq!(b.assertions[0].assertion.id, "c299", "newest first");
    let kept = listed(&b);
    assert!(kept > 0, "the charter leaves entities their share:\n{md}");
    assert!(
        b.truncated[..300 - kept]
            .iter()
            .all(|id| id.starts_with('f')),
        "{:?}",
        b.truncated
    );
    let dropped: Vec<String> = (0..300 - shown).map(|i| format!("c{i:03}")).collect();
    assert_eq!(
        b.truncated[300 - kept..],
        dropped,
        "oldest dropped, lowest first"
    );
    let line = format!(
        "Truncated to fit the budget: {} decisions not shown; call context_get for the full set",
        300 - shown
    );
    assert!(b.warnings.contains(&line), "{:?}", b.warnings);
    assert!(md.contains(&line), "{md}");
}

#[test]
fn the_charter_ranks_user_then_confirmed_then_newest() {
    // Each about its own entity, so the per-entity cap stays out of it. The
    // fixture's default source is a user quote; the extractor's own reading
    // of the conversation is not.
    let mut extracted = constraint("ext", &["e1"], "Extracted", Domain::Business);
    extracted.author = Author::extractor("ws", "claude");
    extracted.source = Source::new(SourceKind::AgentTurn, None);
    extracted.recorded_at = 50;
    let mut user_provisional = constraint("user-prov", &["e2"], "Stated", Domain::Business);
    user_provisional.status = AssertionStatus::Provisional;
    let mut old = constraint("old", &["e3"], "Old", Domain::Business);
    old.recorded_at = 1;
    let mut new = constraint("new", &["e4"], "New", Domain::Business);
    new.recorded_at = 2;
    // An agent recorded it, but from the user's own words: ranks as the
    // user's, and older than `old`.
    let mut quoted = constraint("quoted", &["e5"], "Quoted", Domain::Business);
    quoted.author = Author::agent("ws", "claude");
    quoted.source = Source::new(SourceKind::UserTurn, Some("t1".into()));
    quoted.recorded_at = 0;
    let g = graph(
        vec![vision("v"), feature("f1", "billing")],
        vec![extracted, user_provisional, old, new, quoted],
        Vec::new(),
    );
    let b = overview(&g, 0);
    assert_eq!(
        ids(b.assertions.iter().map(|a| &a.assertion)),
        ["new", "old", "quoted", "user-prov", "ext"]
    );
}

/// A project shaped like the one the layer failed on: a vision and a hub
/// (`workspace`) most of the product was decided about, a dozen modules
/// anchored in the tree, fifty features each part of a module and serving
/// the hub, seventy-two business decisions two to a feature, implementation
/// detail on the modules and the hub — every text as long as agents write
/// them. The overview's two-per-entity cap shows two of the vision's and the
/// hub's records; a read serves them all.
fn crowded() -> Graph {
    let why = "Because the conversation settled it this way after weighing the options. ";
    let record = |id: String, about: &str, statement: String, domain: Domain| {
        let mut a = assertion(&id, &[about], &statement);
        a.domain = domain;
        a.rationale = why.repeat(4);
        if domain == Domain::Implementation {
            a.paths = vec![format!("src/{about}/{id}.rs")];
        }
        a
    };
    let mut v = vision("v");
    v.summary = "The product in a paragraph. ".repeat(10);
    let mut hub = entity("workspace", "workspace", EntityKind::Topic);
    hub.paths = vec!["src/workspace".into()];
    let mut entities = vec![v, hub];
    let mut assertions = Vec::new();
    let mut relations = Vec::new();
    for i in 0..10 {
        let s = format!("The product is sold to teams, never to one person, rule {i}");
        assertions.push(record(format!("v{i:02}"), "v", s, Domain::Business));
    }
    for i in 0..20 {
        let s = format!("The workspace keeps its navigation floating over the page, rule {i}");
        assertions.push(record(format!("w{i:02}"), "workspace", s, Domain::Business));
    }
    for i in 0..6 {
        let s = format!("The workspace shell renders its sidebar lazily, detail {i}");
        assertions.push(record(
            format!("wi{i}"),
            "workspace",
            s,
            Domain::Implementation,
        ));
    }
    for i in 0..12 {
        let id = format!("m{i:02}");
        let mut m = entity(&id, &format!("module-{i:02}"), EntityKind::Module);
        m.summary = "What this module owns and where it stops. ".repeat(3);
        m.paths = vec![format!("src/{id}")];
        entities.push(m);
        for j in 0..5 {
            let s = format!("Module {i} keeps its state in a store of its own, detail {j}");
            assertions.push(record(format!("{id}i{j}"), &id, s, Domain::Implementation));
        }
    }
    for i in 0..50 {
        let id = format!("f{i:02}");
        let mut f = feature(&id, &format!("feature-{i:02}"));
        f.summary = "What the user gets from this feature. ".repeat(3);
        entities.push(f);
        relations.push(link(&id, &format!("m{:02}", i % 12), Rel::PartOf));
        relations.push(link(&id, "workspace", Rel::Serves));
        for j in 0..if i < 36 { 2 } else { 0 } {
            let s = format!("Feature {i} works the way the user asked for it, rule {j}");
            assertions.push(record(format!("{id}b{j}"), &id, s, Domain::Business));
        }
    }
    graph(entities, assertions, relations)
}

fn listed(b: &Bundle) -> usize {
    b.entities
        .iter()
        .filter(|e| e.reason != EntryReason::Vision)
        .count()
}

/// However many records there are, every read leaves the reader entities to
/// name: the records are clipped to their share of the budget before
/// entities go.
#[test]
fn a_crowded_project_still_serves_entities_to_name() {
    let g = crowded();

    let b = overview(&g, 0);
    let md = render_markdown(&b);
    assert!(
        md.len() <= OVERVIEW_BUDGET_CHARS,
        "{} chars:\n{md}",
        md.len()
    );
    assert!(listed(&b) > 0, "the overview lists no entity:\n{md}");
    assert!(md.contains("`module-"), "no module to name:\n{md}");
    assert!(!b.assertions.is_empty(), "the charter is gone:\n{md}");
    assert!(md.contains("decisions not shown"), "{md}");

    for (what, q) in [
        ("no args", CompileQuery::default()),
        (
            "paths",
            CompileQuery {
                paths: vec!["src/workspace/shell.rs".into()],
                ..Default::default()
            },
        ),
        (
            "query",
            CompileQuery {
                query: Some("workspace navigation".into()),
                ..Default::default()
            },
        ),
        (
            "a feature by name",
            CompileQuery {
                entities: vec!["feature-03".into()],
                ..Default::default()
            },
        ),
    ] {
        let b = compile(&g, &q, None);
        let md = render_markdown(&b);
        assert!(
            md.len() <= DEFAULT_BUDGET_CHARS,
            "{what}: {} chars:\n{md}",
            md.len()
        );
        assert!(listed(&b) > 0, "{what}: no entity served:\n{md}");
        assert!(!b.assertions.is_empty(), "{what}: no record served:\n{md}");
    }
}

/// A read that names an entity serves what was decided about it: when the
/// records are clipped, the neighbours' and the vision's give way before
/// the named entity's.
#[test]
fn a_named_entity_s_records_outlast_the_vision_s_when_clipped() {
    let why = "Because the conversation settled it this way after weighing the options. ";
    let mut entities = vec![vision("v"), feature("f", "checkout")];
    let mut assertions = Vec::new();
    let mut relations = Vec::new();
    for i in 0..24 {
        let s = format!("The product is sold to teams, never to one person, rule {i}");
        let mut a = assertion(&format!("v{i:02}"), &["v"], &s);
        a.domain = Domain::Business;
        a.rationale = why.repeat(3);
        assertions.push(a);
    }
    let mut decided = assertion("fd", &["f"], "Checkout takes one card per order");
    decided.domain = Domain::Business;
    assertions.push(decided);
    for i in 0..30 {
        let id = format!("n{i:02}");
        let mut n = feature(&id, &format!("neighbour-{i:02}"));
        n.summary = "What the user gets from this feature. ".repeat(8);
        entities.push(n);
        relations.push(link(&id, "f", Rel::Serves));
    }
    let g = graph(entities, assertions, relations);

    let q = CompileQuery {
        entities: vec!["checkout".into()],
        ..Default::default()
    };
    let b = compile(&g, &q, None);
    let md = render_markdown(&b);
    assert!(
        md.len() <= DEFAULT_BUDGET_CHARS,
        "{} chars:\n{md}",
        md.len()
    );
    assert!(
        md.contains("decisions not shown"),
        "nothing was clipped:\n{md}"
    );
    assert!(
        ids(b.assertions.iter().map(|a| &a.assertion)).contains(&"fd"),
        "the named entity's record was clipped:\n{md}"
    );
}

#[test]
fn the_overview_mode_of_compile_is_the_overview() {
    let g = project(3);
    let q = CompileQuery {
        overview: true,
        entities: vec!["billing".into()],
        ..Default::default()
    };
    assert_eq!(compile(&g, &q, None), overview(&g, 0));
}

#[test]
fn an_empty_project_has_an_empty_overview() {
    assert_eq!(render_markdown(&overview(&Graph::default(), 0)), "");
}
