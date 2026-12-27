//! A small reference database. Three typed nodes and two groups are permanent.
//! Edges are a bag of identified pairs. No inverse indexes or undo log here.
use libmeros::{
    MerosError, ObjectId as Id,
    Provenance::{self, Declared, Observed},
    RoleJoinExt, Store, Transaction,
    composition::ObjectRead,
};
use std::collections::{BTreeMap, BTreeSet};

type Pair = (Id, Id);

#[derive(Clone)]
struct Model {
    nodes: [Id; 3],
    groups: [Id; 2],
    values: [(usize, Provenance); 3],
    members: [BTreeSet<Id>; 2],
    edges: BTreeMap<Id, Pair>,
}

impl Model {
    fn seed(db: &mut Store) -> Self {
        db.register_type::<usize>("node").unwrap();
        db.register_data_relation("edge", [("s", "node"), ("t", "node")])
            .unwrap();
        Self {
            nodes: std::array::from_fn(|i| db.insert(i, Declared).unwrap()),
            groups: std::array::from_fn(|_| db.create_scope([], Declared).unwrap().object_id()),
            values: std::array::from_fn(|i| (i, Declared)),
            members: Default::default(),
            edges: BTreeMap::new(),
        }
    }

    fn check(&self, db: &Store) {
        let ids: Vec<_> = self
            .nodes
            .into_iter()
            .chain(self.groups)
            .chain(self.edges.keys().copied())
            .collect();
        assert_eq!(db.object_ids(), ids);
        assert!(db.objects_of_type("node").eq(self.nodes));
        assert!(
            db.relations_of("edge")
                .unwrap()
                .eq(self.edges.keys().copied())
        );
        for (g, set) in self.groups.into_iter().zip(&self.members) {
            assert!(db.members(g).unwrap().eq(set.iter().copied()));
            for x in self.nodes {
                assert_eq!(db.contains_member(g, x).unwrap(), set.contains(&x));
            }
        }
        for (&rid, &(s, t)) in &self.edges {
            assert!(db.bindings_of(rid).unwrap().eq([("s", s), ("t", t)]));
            assert_eq!(db.provenance_of(rid), Some(Declared));
        }
        for (x, (val, tag)) in self.nodes.into_iter().zip(self.values) {
            assert_eq!(db.get::<usize>(x), Ok(&val));
            assert_eq!(db.provenance_of(x), Some(tag));
            let incident = |&(s, t): &Pair| s == x || t == x;
            let expected = self
                .edges
                .iter()
                .filter_map(|(&r, p)| incident(p).then_some(r));
            assert!(db.involving("edge", x).unwrap().eq(expected.clone()));
            assert!(db.involving_any("edge", &[x, x]).unwrap().eq(expected));
            for role in ["s", "t"] {
                let expect = self.edges.iter().filter_map(|(&id, &(s, t))| {
                    let endpoint = if role == "s" { s } else { t };
                    (endpoint == x).then_some(id)
                });
                assert!(db.involving_role("edge", role, x).unwrap().eq(expect));
            }
            let outgoing = self
                .edges
                .iter()
                .filter_map(|(&r, &(s, t))| (s == x).then_some((r, t)));
            assert!(
                db.related(x, "edge", "s", "t")
                    .unwrap()
                    .map(|(r, t)| (r.object_id(), t))
                    .eq(outgoing)
            );
            for y in self.nodes {
                let query = [("t", y), ("s", x), ("s", x)];
                let matches = self
                    .edges
                    .iter()
                    .filter_map(|(&r, &p)| (p == (x, y)).then_some(r));
                assert_eq!(
                    db.find_equivalent("edge", &query).unwrap(),
                    matches.clone().next()
                );
                assert!(db.equivalent_instances("edge", &query).unwrap().eq(matches));
            }
        }
        let joined = self
            .nodes
            .into_iter()
            .flat_map(|x| self.edges.values().copied().filter(move |p| p.0 == x));
        assert!(
            self.nodes
                .into_iter()
                .role_join(db, "edge", "s", "t")
                .unwrap()
                .eq(joined)
        );
    }

    fn probe_removal(&self, db: &mut Store, x: Id) {
        let mut blockers = Vec::new();
        for (group, set) in self.groups.into_iter().zip(&self.members) {
            if set.contains(&x) {
                blockers.push(group);
            }
        }
        for (&r, &(s, t)) in &self.edges {
            if s == x || t == x {
                blockers.push(r);
            }
        }
        let expected = if blockers.is_empty() {
            Ok(())
        } else {
            Err(MerosError::Referenced {
                object: x,
                blockers,
            })
        };
        let mut probe = db.begin_transaction();
        assert_eq!(probe.remove(x), expected);
        probe.rollback();
    }

    // Return whether this operation alone must advance the commit revision.
    fn edit(&mut self, tx: &mut Transaction<'_>, word: usize, high: &mut u64) -> bool {
        let i = word % 3;
        let x = self.nodes[i];
        let y = self.nodes[(word / 3) % 3];
        let g = word / 9 % 2;
        match word / 18 % 6 {
            0 => {
                tx.add_member(self.groups[g], x).unwrap();
                self.members[g].insert(x)
            }
            1 => {
                tx.remove_member(self.groups[g], x).unwrap();
                self.members[g].remove(&x)
            }
            2 => {
                tx.update_payload(x, word, Observed).unwrap();
                self.values[i] = (word, Observed);
                true
            }
            3 | 4 if self.edges.len() < 12 => {
                let r = tx
                    .insert_relation("edge", &[("s", x), ("t", y)], Declared)
                    .unwrap()
                    .object_id();
                *high += 1;
                assert_eq!(r.as_raw(), *high);
                assert!(self.edges.insert(r, (x, y)).is_none());
                true
            }
            _ => {
                let Some((&id, _)) = self.edges.iter().nth(word / 108 % self.edges.len().max(1))
                else {
                    return false;
                };
                tx.remove(id).unwrap();
                self.edges.remove(&id);
                true
            }
        }
    }
}

fn replay(mut seed: u64, steps: usize) {
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut db = Store::new();
    let mut model = Model::seed(&mut db);
    let mut high = model.groups[1].as_raw();
    let mut revision = db.revision().as_u64();
    for tick in 0..steps {
        let mut staged = model.clone();
        let mut tx = db.begin_transaction();
        let mut changed = false;
        for _ in 0..=next() % 4 {
            changed |= staged.edit(&mut tx, next(), &mut high);
        }
        staged.check(&tx);
        assert_eq!(tx.revision().as_u64(), revision);
        match tick % 6 {
            0 | 1 => {
                let ghost = Id::from_raw(high + 1).unwrap();
                let first = MerosError::NotFound(ghost);
                assert_eq!(tx.remove(ghost), Err(first.clone()));
                assert_eq!(tx.insert(0usize, Declared), Err(first.clone()));
                assert_eq!(tx.commit(), Err(first));
            }
            2 => drop(tx),
            3 => {
                tx.rollback();
                drop(tx);
            }
            _ => {
                tx.commit().unwrap();
                revision += u64::from(changed);
                model = staged;
            }
        }
        model.probe_removal(&mut db, model.nodes[next() % 3]);
        assert_eq!(db.revision().as_u64(), revision, "tick {tick}");
        model.check(&db);
    }
}

#[test]
fn mixed_transactions_agree_with_flat_records() {
    for seed in [1, 0xdead_beef, 0x4711_0001] {
        replay(seed, 128);
    }
}

#[test]
#[ignore = "extended differential replay in release mode"]
fn ten_thousand_transactions() {
    replay(0x6a74_3b4c_5d6e_7f80, 10_000);
}
