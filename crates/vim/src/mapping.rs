use crate::key::{Key, Step, parse_steps};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapMode {
    Normal,
    Insert,
    Visual,
    Operator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub lhs: Vec<Key>,
    pub rhs: Vec<Step>,
    pub noremap: bool,
}

// a mode, whether its mappings are non recursive, and the (lhs, rhs) pairs
pub type Table = (MapMode, bool, Vec<(String, String)>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mappings {
    normal: Vec<Mapping>,
    insert: Vec<Mapping>,
    visual: Vec<Mapping>,
    operator: Vec<Mapping>,
}

impl Mappings {
    fn table(&self, mode: MapMode) -> &Vec<Mapping> {
        match mode {
            MapMode::Normal => &self.normal,
            MapMode::Insert => &self.insert,
            MapMode::Visual => &self.visual,
            MapMode::Operator => &self.operator,
        }
    }

    fn table_mut(&mut self, mode: MapMode) -> &mut Vec<Mapping> {
        match mode {
            MapMode::Normal => &mut self.normal,
            MapMode::Insert => &mut self.insert,
            MapMode::Visual => &mut self.visual,
            MapMode::Operator => &mut self.operator,
        }
    }

    pub fn add(&mut self, mode: MapMode, lhs: &str, rhs: &str, noremap: bool, leader: &str) {
        let lhs_keys: Vec<Key> = parse_steps(lhs, leader)
            .into_iter()
            .filter_map(|s| match s {
                Step::Key(k) => Some(k),
                Step::Action(_) => None,
            })
            .collect();
        if lhs_keys.is_empty() {
            return;
        }
        let table = self.table_mut(mode);
        table.retain(|m| m.lhs != lhs_keys);
        table.push(Mapping {
            lhs: lhs_keys,
            rhs: parse_steps(rhs, leader),
            noremap,
        });
    }

    pub fn is_empty(&self) -> bool {
        self.normal.is_empty()
            && self.insert.is_empty()
            && self.visual.is_empty()
            && self.operator.is_empty()
    }

    // the mapping typed so far, and whether a longer one could still follow
    pub fn lookup(&self, mode: MapMode, typed: &[Key]) -> (Option<&Mapping>, bool) {
        let table = self.table(mode);
        let exact = table.iter().find(|m| m.lhs == typed);
        let longer = table
            .iter()
            .any(|m| m.lhs.len() > typed.len() && m.lhs.starts_with(typed));
        (exact, longer)
    }

    // `nmap`, `imap` ... style tables from the config
    pub fn from_tables(leader: &str, tables: &[Table]) -> Self {
        let mut out = Self::default();
        for (mode, noremap, pairs) in tables {
            for (lhs, rhs) in pairs {
                out.add(*mode, lhs, rhs, *noremap, leader);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_reports_prefixes() {
        use crate::key::parse_keys as keys_of;
        let mut m = Mappings::default();
        m.add(MapMode::Insert, "jk", "<esc>", true, " ");
        m.add(MapMode::Normal, "<leader>w", ":w<cr>", false, " ");
        m.add(MapMode::Normal, "<leader>wa", ":wa<cr>", false, " ");
        let (exact, longer) = m.lookup(MapMode::Insert, &keys_of("j"));
        assert!(exact.is_none() && longer);
        let (exact, longer) = m.lookup(MapMode::Insert, &keys_of("jk"));
        assert!(exact.is_some() && !longer);
        let (exact, longer) = m.lookup(MapMode::Normal, &keys_of(" w"));
        assert!(exact.is_some() && longer);
    }
}
