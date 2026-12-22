use super::*;

/// v1 ScreenElementRef.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementRef {
    pub id: String,
    pub target_id: String,
    pub observation_id: String,
    pub surface_generation: u64,
}

/// v1 ScreenPointRef.
#[derive(Debug, Clone, PartialEq)]
pub struct PointRef {
    pub observation_id: String,
    pub region_id: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionKind {
    Window,
    Viewport,
    Document,
    Element,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionBounds {
    pub kind: Option<RegionKind>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub pixel_width: Option<f64>,
    pub pixel_height: Option<f64>,
    pub scale: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Region {
    pub(super) kind: Option<RegionKind>,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) pixel_width: f64,
    pub(super) pixel_height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedPoint<'a> {
    pub target_id: &'a str,
    pub x: f64,
    pub y: f64,
    pub document: bool,
}

pub(super) const MAX_OBSERVATION_TARGETS: usize = 32;

pub(super) const MAX_OBSERVATION_PAGES: usize = 32;

#[derive(Debug)]
pub(super) struct IndexEntry {
    pub(super) observation_id: String,
    /// Later pages of the same read, by the ref ids each one issued.
    pub(super) page_of: HashMap<String, String>,
    pub(super) surface_generation: u64,
    pub(super) tokens: HashMap<String, String>,
    pub(super) editable: HashSet<String>,
    /// In insertion order, as v1's Map.
    pub(super) regions: Vec<(String, Region)>,
    pub(super) pages: VecDeque<(String, Vec<String>)>,
    pub(super) last_used: AtomicU64,
    pub(super) last_access: Mutex<Instant>,
}

impl Default for IndexEntry {
    fn default() -> Self {
        Self {
            observation_id: String::new(),
            page_of: HashMap::new(),
            surface_generation: 0,
            tokens: HashMap::new(),
            editable: HashSet::new(),
            regions: Vec::new(),
            pages: VecDeque::new(),
            last_used: AtomicU64::new(0),
            last_access: Mutex::new(Instant::now()),
        }
    }
}

/// v1 ObservationIndex. Targets keep JavaScript Map order: a target set again keeps its place.
#[derive(Debug, Default)]
pub struct ObservationIndex {
    pub(super) by_target: Vec<(String, IndexEntry)>,
    pub(super) clock: AtomicU64,
}

impl ObservationIndex {
    pub(super) fn touch(&self, entry: &IndexEntry) {
        entry.last_used.fetch_max(
            self.clock.fetch_add(1, Ordering::Relaxed),
            Ordering::Relaxed,
        );
        *entry.last_access.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }
    pub(super) fn entry(&self, target_id: &str) -> Option<&IndexEntry> {
        self.by_target
            .iter()
            .find(|(id, _)| id == target_id)
            .map(|(_, e)| {
                self.touch(e);
                e
            })
    }
    pub(super) fn entry_mut(&mut self, target_id: &str) -> Option<&mut IndexEntry> {
        let tick = self.clock.fetch_add(1, Ordering::Relaxed);
        self.by_target
            .iter_mut()
            .find(|(id, _)| id == target_id)
            .map(|(_, e)| {
                e.last_used.store(tick, Ordering::Relaxed);
                *e.last_access.get_mut().unwrap_or_else(|e| e.into_inner()) = Instant::now();
                e
            })
    }

    pub fn put(
        &mut self,
        target_id: &str,
        observation_id: &str,
        surface_generation: u64,
        tokens: HashMap<String, String>,
        editable: HashSet<String>,
    ) {
        let tick = self.clock.fetch_add(1, Ordering::Relaxed);
        let entry = IndexEntry {
            observation_id: observation_id.to_owned(),
            surface_generation,
            tokens,
            editable,
            last_used: AtomicU64::new(tick),
            ..IndexEntry::default()
        };
        match self.by_target.iter_mut().find(|(id, _)| id == target_id) {
            Some((_, existing)) => *existing = entry,
            None => self.by_target.push((target_id.to_owned(), entry)),
        }
        if self.by_target.len() > MAX_OBSERVATION_TARGETS
            && let Some(oldest) = self
                .by_target
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, e))| e.last_used.load(Ordering::Relaxed))
                .map(|(i, _)| i)
        {
            self.by_target.remove(oldest);
        }
    }

    /// Adds a later page of the target's current read; false when that read is no longer current.
    pub fn add_page(
        &mut self,
        target_id: &str,
        base_observation_id: &str,
        observation_id: &str,
        tokens: &HashMap<String, String>,
        editable: &HashSet<String>,
    ) -> bool {
        let Some(entry) = self.entry_mut(target_id) else {
            return false;
        };
        if entry.observation_id != base_observation_id {
            return false;
        }
        for (id, token) in tokens {
            entry.tokens.insert(id.clone(), token.clone());
            entry.page_of.insert(id.clone(), observation_id.to_owned());
            entry.editable.remove(id);
        }
        entry.editable.extend(
            editable
                .iter()
                .filter(|id| tokens.contains_key(*id))
                .cloned(),
        );
        entry
            .pages
            .push_back((observation_id.to_owned(), tokens.keys().cloned().collect()));
        while entry.pages.len() > MAX_OBSERVATION_PAGES {
            let Some((page, ids)) = entry.pages.pop_front() else {
                break;
            };
            for id in ids {
                if entry.page_of.get(&id) == Some(&page)
                    && !entry.pages.iter().any(|(_, ids)| ids.contains(&id))
                {
                    entry.page_of.remove(&id);
                    entry.tokens.remove(&id);
                    entry.editable.remove(&id);
                }
            }
        }
        true
    }

    /// The entry when the ref was issued by that observation: the read, or the page that carried it.
    pub(super) fn current(&self, element: &ElementRef) -> Option<&IndexEntry> {
        let entry = self.entry(&element.target_id)?;
        let issued_by = entry
            .page_of
            .get(&element.id)
            .unwrap_or(&entry.observation_id);
        (*issued_by == element.observation_id
            && entry.surface_generation == element.surface_generation)
            .then_some(entry)
    }

    pub fn resolve_element(&self, element: &ElementRef) -> Option<&str> {
        self.current(element)?
            .tokens
            .get(&element.id)
            .map(String::as_str)
    }

    /// Points the target's references at the tokens a later read of the same window gave them.
    pub fn carry_tokens(&mut self, target_id: &str, carried: &HashMap<String, String>) {
        if let Some(entry) = self.entry_mut(target_id) {
            for token in entry.tokens.values_mut() {
                if let Some(now) = carried.get(token) {
                    token.clone_from(now);
                }
            }
        }
    }

    pub fn is_editable(&self, element: &ElementRef) -> bool {
        self.current(element)
            .is_some_and(|e| e.editable.contains(&element.id))
    }

    pub fn put_region(
        &mut self,
        target_id: &str,
        observation_id: &str,
        region_id: &str,
        bounds: RegionBounds,
    ) -> bool {
        let Some(entry) = self.entry_mut(target_id) else {
            return false;
        };
        if entry.observation_id != observation_id
            || ![bounds.x, bounds.y, bounds.width, bounds.height]
                .iter()
                .all(|v| v.is_finite())
            || bounds.width <= 0.0
            || bounds.height <= 0.0
        {
            return false;
        }
        let scale = bounds.scale.unwrap_or(1.0);
        let region = Region {
            kind: bounds.kind,
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
            pixel_width: bounds.pixel_width.unwrap_or(bounds.width * scale),
            pixel_height: bounds.pixel_height.unwrap_or(bounds.height * scale),
        };
        match entry.regions.iter_mut().find(|(id, _)| id == region_id) {
            Some((_, existing)) => *existing = region,
            None => entry.regions.push((region_id.to_owned(), region)),
        }
        true
    }

    pub fn resolve_point(&self, point: &PointRef) -> Option<ResolvedPoint<'_>> {
        if !point.x.is_finite() || !point.y.is_finite() {
            return None;
        }
        for (target_id, entry) in &self.by_target {
            if entry.observation_id != point.observation_id {
                continue;
            }
            let (_, bounds) = entry
                .regions
                .iter()
                .find(|(id, _)| *id == point.region_id)?;
            if point.x < 0.0
                || point.y < 0.0
                || point.x >= bounds.pixel_width
                || point.y >= bounds.pixel_height
            {
                return None;
            }
            self.touch(entry);
            return Some(ResolvedPoint {
                target_id,
                x: bounds.x + (point.x * bounds.width) / bounds.pixel_width,
                y: bounds.y + (point.y * bounds.height) / bounds.pixel_height,
                document: bounds.kind == Some(RegionKind::Document),
            });
        }
        None
    }

    pub fn invalidate_target(&mut self, target_id: &str) {
        self.by_target.retain(|(id, _)| id != target_id);
    }

    /// Screenshot points name pixels, which any input can scroll or replace; element refs remain.
    pub fn invalidate_points(&mut self, target_id: &str) {
        if let Some(entry) = self.entry_mut(target_id) {
            entry.regions.clear();
        }
    }
}
