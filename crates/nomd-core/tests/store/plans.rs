//! A plan and its steps, recorded in one write (#905).

use nomd_core::{PlanStep, Progress};

use super::*;

fn step(title: &str, after: Option<&[usize]>) -> PlanStep {
    PlanStep {
        item: NewItem::new(Kind::Task, title),
        after: after.map(<[usize]>::to_vec),
    }
}

fn plan() -> NewItem {
    NewItem::new(Kind::Task, "The plan")
}

fn finish(s: &mut Store, id: i64) {
    s.start_item(id, "cli").unwrap();
    done(s, id).unwrap();
}

#[test]
fn a_plan_brings_its_steps_in_their_order() {
    let mut s = store();
    let steps = vec![
        step("One", None),
        step("Two", None),
        step("Apart", Some(&[])),
        step("Last", Some(&[2, 3, 3])),
    ];
    let made = s.create_plan(plan(), steps).unwrap();
    let [one, two, apart, last] = made.steps[..] else {
        panic!("{made:?}");
    };
    for id in &made.steps {
        assert_eq!(s.get_item(*id).unwrap().parent_id, Some(made.id));
    }
    let progress = |s: &Store| {
        let p = s.show(made.id).unwrap().progress();
        assert_eq!(p, s.progress_by_item().unwrap().get(&made.id).copied());
        p.unwrap()
    };
    assert_eq!(todo_ids(&s), [one, apart]);
    assert_eq!(progress(&s), Progress { done: 0, total: 4 });
    finish(&mut s, one);
    assert_eq!(todo_ids(&s), [two, apart]);
    finish(&mut s, two);
    // It waits on every step it names.
    assert_eq!(todo_ids(&s), [apart]);
    finish(&mut s, apart);
    assert_eq!(todo_ids(&s), [last]);
    assert_eq!(progress(&s), Progress { done: 3, total: 4 });
    // A step dropped does not count; the plan's own task comes last.
    s.set_status(last, Status::Discarded, None).unwrap();
    assert_eq!(progress(&s), Progress { done: 3, total: 3 });
    assert_eq!(todo_ids(&s), [made.id]);
}

#[test]
fn a_step_refused_leaves_no_plan() {
    let mut s = store();
    let refused =
        |s: &mut Store, bad: PlanStep| invalid(s.create_plan(plan(), vec![step("One", None), bad]));
    for after in [0, 2, 9] {
        let e = refused(&mut s, step("Two", Some(&[after])));
        assert!(e.contains(&format!("step 2: after: {after} is not")), "{e}");
    }
    assert!(refused(&mut s, step(" ", None)).starts_with("step 2: "));
    let mut tagged = step("Two", None);
    tagged.item.tags = vec!["no-such-topic".into()];
    assert!(refused(&mut s, tagged).starts_with("step 2: "));
    invalid(s.create_plan(plan(), Vec::new()));
    assert_eq!(s.last_item_id().unwrap(), 0);
}
