//! Ways to rule out most rules for an element without matching selectors.

use super::selector::{Part, Selector};

/// Something an element has that a selector can ask for.
#[derive(Clone, Copy)]
pub enum Key<'a> {
    Id(&'a str),
    Class(&'a str),
    Tag(&'a str),
    Attr(&'a str),
    Any,
}

impl<'a> Key<'a> {
    /// FNV-1a. Collisions only cost time, as the whole selector is checked.
    pub fn hash(self) -> u32 {
        let (kind, name) = match self {
            Key::Any => return 0,
            Key::Id(name) => (b'#', name),
            Key::Class(name) => (b'.', name),
            Key::Tag(name) => (b'<', name),
            Key::Attr(name) => (b'[', name),
        };
        let step = |hash: u32, b: u8| (hash ^ u32::from(b)).wrapping_mul(0x0100_0193);
        name.bytes().fold(step(0x811c_9dc5, kind), step)
    }

    fn from_part(part: &'a Part) -> Key<'a> {
        match part {
            Part::Id(id) => Key::Id(id),
            Part::Class(class) => Key::Class(class),
            Part::Tag(tag) => Key::Tag(tag),
            Part::Attr { name, .. } => Key::Attr(name),
            Part::Root => Key::Tag("html"),
            _ => Key::Any,
        }
    }

    /// The rarest things that the last part of a selector asks for, of which
    /// an element needs at least one.
    pub fn of(selector: &'a Selector) -> Vec<Key<'a>> {
        let rarity = |key: &Key| match key {
            Key::Id(_) => 4,
            Key::Class(_) => 3,
            Key::Attr(_) => 2,
            Key::Tag(_) => 1,
            Key::Any => 0,
        };
        let last = || selector.parts.iter().take_while(|p| !p.is_combinator());
        let key = last().map(Key::from_part).max_by_key(rarity).unwrap_or(Key::Any);
        if let Key::Any = key
            && let Some(list) = last().find_map(|p| if let Part::Is(list) = p { Some(list) } else { None })
        {
            return list.iter().flat_map(Key::of).collect();
        }
        vec![key]
    }
}

/// Rules by the hash of one key that each needs an element to have. Looking up
/// all keys of an element finds every rule that can match it.
pub struct Index {
    /// Hashes and numbers of rules, sorted.
    entries: Vec<(u32, u32)>,
    /// Where the entries start whose hashes have the same highest bits, and
    /// where the last ones end.
    starts: Vec<u32>,
    /// How far to shift a hash to get an index into `starts`.
    shift: u32,
}

impl Index {
    /// Expects the selectors with the numbers of their rules.
    pub fn new<'a>(selectors: impl Iterator<Item = (u32, &'a Selector)>) -> Index {
        let mut entries: Vec<_> =
            selectors.flat_map(|(number, s)| Key::of(s).into_iter().map(move |key| (key.hash(), number))).collect();
        entries.sort_unstable();
        entries.dedup();
        // About one entry for each start.
        let bits = entries.len().next_power_of_two().ilog2().clamp(1, 20);
        let shift = 32 - bits;
        let mut starts = vec![0; (1 << bits) + 1];
        for (hash, _) in &entries {
            starts[(hash >> shift) as usize + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        Index { entries, starts, shift }
    }

    /// The numbers of the rules filed under a key. Rules with `:is()` can be
    /// under several.
    pub fn candidates(&self, key: Key) -> impl Iterator<Item = u32> + '_ {
        let hash = key.hash();
        let bucket = (hash >> self.shift) as usize;
        let range = self.starts[bucket] as usize..self.starts[bucket + 1] as usize;
        self.entries[range].iter().filter(move |(h, _)| *h == hash).map(|(_, number)| *number)
    }
}

/// Hashes of ids, classes and tags that a selector needs ancestors to have.
/// Unused ones are 0.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ancestors([u32; 3]);

impl Ancestors {
    pub fn of(selector: &Selector) -> Ancestors {
        let mut hashes = Ancestors::default();
        let mut slots = hashes.0.iter_mut();
        // What comes before "+" or "~" is a sibling and not an ancestor.
        let mut is_ancestor = false;
        for part in &selector.parts {
            match part {
                Part::Descendant | Part::Child => is_ancestor = true,
                Part::NextSibling | Part::LaterSibling => is_ancestor = false,
                Part::Id(_) | Part::Class(_) | Part::Tag(_) if is_ancestor => {
                    let Some(slot) = slots.next() else { break };
                    *slot = Key::from_part(part).hash();
                }
                _ => {}
            }
        }
        hashes
    }
}

/// A Bloom filter of the ids, classes and tags of an element's ancestors. It
/// can wrongly claim that something is there, but not the opposite.
#[derive(Clone, Copy, Default)]
pub struct Filter([u64; 8]);

impl Filter {
    fn bits(hash: u32) -> [(usize, u64); 2] {
        [hash, hash >> 9].map(|h| ((h >> 6 & 7) as usize, 1 << (h & 63)))
    }

    pub fn add(&mut self, key: Key) {
        for (word, bit) in Filter::bits(key.hash()) {
            self.0[word] |= bit;
        }
    }

    fn has(&self, hash: u32) -> bool {
        Filter::bits(hash).iter().all(|(word, bit)| self.0[*word] & bit != 0)
    }

    pub fn may_have(&self, key: Key) -> bool {
        self.has(key.hash())
    }

    pub fn may_match(&self, ancestors: &Ancestors) -> bool {
        ancestors.0.iter().all(|hash| *hash == 0 || self.has(*hash))
    }
}

#[cfg(test)]
mod tests {
    use super::super::selector::parse_list;
    use super::*;

    #[test]
    fn finds_candidates() {
        let selectors = parse_list(".a, b, b.a[c], *, [c], :root").unwrap();
        let index = Index::new((0..).zip(&selectors));
        let find = |key| index.candidates(key).collect::<Vec<_>>();
        assert_eq!(find(Key::Class("a")), [0, 2]);
        assert_eq!(find(Key::Tag("b")), [1]);
        assert_eq!(find(Key::Any), [3]);
        assert_eq!(find(Key::Attr("c")), [4]);
        assert_eq!(find(Key::Tag("html")), [5]);
        assert!(find(Key::Id("a")).is_empty());

        // Each of what `:is()` accepts, unless there is something better.
        let selectors = parse_list(":is(.a, p > b, .a i), :is(.a, *), c:is(.a)").unwrap();
        let index = Index::new((0..).zip(&selectors));
        let find = |key| index.candidates(key).collect::<Vec<_>>();
        assert_eq!(find(Key::Class("a")), [0, 1]);
        assert_eq!((find(Key::Tag("b")), find(Key::Tag("i")), find(Key::Tag("p"))), (vec![0], vec![0], vec![]));
        assert_eq!((find(Key::Any), find(Key::Tag("c"))), (vec![1], vec![2]));
        let index = Index::new(std::iter::empty());
        assert_eq!(index.candidates(Key::Any).count() + index.candidates(Key::Tag("b")).count(), 0);
    }

    #[test]
    fn filters_by_ancestors() {
        let mut filter = Filter::default();
        [Key::Tag("div"), Key::Class("a"), Key::Id("b")].into_iter().for_each(|k| filter.add(k));
        let may_match = |css: &str| filter.may_match(&Ancestors::of(&parse_list(css).unwrap()[0]));
        assert!(may_match("p.x") && may_match("div .a > p") && may_match("#b [y] p"));
        assert!(may_match("div .sibling + p") && may_match(".a > .sibling ~ i p") == may_match("i p"));
        assert!(!may_match(".missing p") && !may_match(".a #a p"));
    }
}
