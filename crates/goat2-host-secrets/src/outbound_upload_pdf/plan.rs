//! Shared bounded PDF role and content-stream planner for `outbound_upload_pdf`.
//!
//! Resolves revision-complete `/EF` attachments, document/content roles (`/Contents`, `/Metadata`,
//! `/ToUnicode`, `/JS`, `/OpenAction`, `/AA`), indirect `/Contents` arrays, and deduplicated
//! shared `/Resources` font maps under `PdfBudget`.

use std::collections::{HashMap, HashSet};

use super::filters::pdf_violation;
use super::syntax::{MAX_PDF_NESTING, ObjId, PdfBudget, Pv};
use super::text::MAX_FONT_CMAP_FANOUT;
use crate::outbound_upload_guard::OutboundUploadViolation;

fn collect_tounicode_refs(
    val: &Pv,
    out: &mut Vec<ObjId>,
    depth: usize,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF /ToUnicode reference nesting depth exceeded",
        ));
    }
    budget.spend(1, member)?;
    match val {
        Pv::Ref(id) if !out.contains(id) => {
            if out.len() >= MAX_FONT_CMAP_FANOUT {
                return Err(pdf_violation(
                    "pdf_limit_exceeded",
                    member,
                    "PDF font ToUnicode CMap fanout exceeds safe scan limit",
                ));
            }
            out.push(*id);
        }
        Pv::Ambiguous(items) => {
            for item in items {
                collect_tounicode_refs(item, out, depth + 1, budget, member)?;
            }
        }
        _ => {}
    }
    Ok(())
}

const MAX_RESOLVED_DICTS: usize = 64;

fn resolve_all_dicts<'a>(
    all_revs: &'a HashMap<ObjId, Vec<Pv>>,
    val: Option<&'a Pv>,
    depth: usize,
    sets: (&mut HashSet<ObjId>, &mut HashSet<ObjId>),
    out: &mut Vec<&'a HashMap<String, Pv>>,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    let (in_stack, visited) = sets;
    if depth > 16 {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF dictionary reference depth limit exceeded",
        ));
    }
    let Some(v) = val else { return Ok(()) };
    budget.spend(1, member)?;
    match v {
        Pv::Dict(d) => {
            if out.len() >= MAX_RESOLVED_DICTS {
                return Err(pdf_violation(
                    "pdf_limit_exceeded",
                    member,
                    "PDF dictionary fanout limit exceeded",
                ));
            }
            out.push(d);
        }
        Pv::Ref(id) => {
            if in_stack.contains(id) {
                return Err(pdf_violation(
                    "corrupt_pdf_stream",
                    member,
                    "cyclic PDF indirect object reference",
                ));
            }
            if !visited.insert(*id) {
                return Ok(());
            }
            in_stack.insert(*id);
            if let Some(revs) = all_revs.get(id) {
                for r in revs {
                    resolve_all_dicts(
                        all_revs,
                        Some(r),
                        depth + 1,
                        (in_stack, visited),
                        out,
                        budget,
                        member,
                    )?;
                }
            }
            in_stack.remove(id);
        }
        Pv::Ambiguous(items) => {
            for item in items {
                resolve_all_dicts(
                    all_revs,
                    Some(item),
                    depth + 1,
                    (in_stack, visited),
                    out,
                    budget,
                    member,
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn resolve_dicts_checked<'a>(
    all_revs: &'a HashMap<ObjId, Vec<Pv>>,
    val: Option<&'a Pv>,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<Vec<&'a HashMap<String, Pv>>, OutboundUploadViolation> {
    let mut out = Vec::new();
    let mut in_stack = HashSet::new();
    let mut visited = HashSet::new();
    resolve_all_dicts(
        all_revs,
        val,
        0,
        (&mut in_stack, &mut visited),
        &mut out,
        budget,
        member,
    )?;
    Ok(out)
}

fn build_resource_font_map(
    res_dicts: &[&HashMap<String, Pv>],
    all_revs: &HashMap<ObjId, Vec<Pv>>,
    fallback_fonts: &mut HashMap<String, Vec<ObjId>>,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<HashMap<String, Vec<ObjId>>, OutboundUploadViolation> {
    let mut local: HashMap<String, Vec<ObjId>> = HashMap::new();
    for res_dict in res_dicts {
        let font_tables = resolve_dicts_checked(all_revs, res_dict.get("Font"), budget, member)?;
        for fonts in font_tables {
            for (font_name, font_val) in fonts {
                budget.spend(1, member)?;
                let font_dicts = resolve_dicts_checked(all_revs, Some(font_val), budget, member)?;
                if font_dicts.is_empty() {
                    continue;
                }
                // Always record an explicit local entry (even empty `Vec` for fonts lacking
                // `/ToUnicode`, e.g. Helvetica) so local fonts never borrow unrelated pages' maps.
                let entry = local.entry(font_name.clone()).or_default();
                let before_len = entry.len();
                for fd in font_dicts {
                    if let Some(tu_val) = fd.get("ToUnicode") {
                        collect_tounicode_refs(tu_val, entry, 0, budget, member)?;
                    }
                }
                let added = entry.len().saturating_sub(before_len);
                let base_cost = if before_len == 0 {
                    font_name.len() + 8
                } else {
                    0
                };
                budget.charge_retained(base_cost.saturating_add(added * 16), member)?;
                if !entry.is_empty() {
                    let fb = fallback_fonts.entry(font_name.clone()).or_default();
                    for &cid in entry.iter() {
                        if fb.len() <= MAX_FONT_CMAP_FANOUT && !fb.contains(&cid) {
                            budget.charge_retained(16, member)?;
                            fb.push(cid);
                        }
                    }
                }
            }
        }
    }
    Ok(local)
}

fn resolve_contents_sequences(
    val: Option<&Pv>,
    all_revs: &HashMap<ObjId, Vec<Pv>>,
    depth: usize,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<Vec<Vec<ObjId>>, OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF /Contents nesting depth exceeded",
        ));
    }
    let Some(v) = val else {
        return Ok(Vec::new());
    };
    budget.spend(1, member)?;
    match v {
        Pv::Ref(id) => {
            let mut seqs = Vec::new();
            let mut had_arr = false;
            if let Some(revs) = all_revs.get(id) {
                for r in revs {
                    if let Pv::Arr(items) = r {
                        had_arr = true;
                        let mut one = Vec::new();
                        for item in items {
                            for sub in resolve_contents_sequences(
                                Some(item),
                                all_revs,
                                depth + 1,
                                budget,
                                member,
                            )? {
                                one.extend(sub);
                            }
                        }
                        if !one.is_empty() {
                            seqs.push(one);
                        }
                    }
                }
            }
            if !had_arr {
                seqs.push(vec![*id]);
            }
            Ok(seqs)
        }
        Pv::Arr(items) => {
            let mut one = Vec::new();
            for item in items {
                for sub in
                    resolve_contents_sequences(Some(item), all_revs, depth + 1, budget, member)?
                {
                    one.extend(sub);
                }
            }
            Ok(if one.is_empty() {
                Vec::new()
            } else {
                vec![one]
            })
        }
        Pv::Ambiguous(items) => {
            let mut seqs = Vec::new();
            for item in items {
                seqs.extend(resolve_contents_sequences(
                    Some(item),
                    all_revs,
                    depth + 1,
                    budget,
                    member,
                )?);
            }
            Ok(seqs)
        }
        _ => Ok(Vec::new()),
    }
}

fn collect_refs_recursive(
    val: Option<&Pv>,
    all_revs: &HashMap<ObjId, Vec<Pv>>,
    out: &mut HashSet<ObjId>,
    depth: usize,
    budget: &mut PdfBudget,
    member: Option<&str>,
) -> Result<(), OutboundUploadViolation> {
    if depth > MAX_PDF_NESTING {
        return Err(pdf_violation(
            "pdf_limit_exceeded",
            member,
            "PDF role reference nesting depth exceeded",
        ));
    }
    let Some(v) = val else { return Ok(()) };
    budget.spend(1, member)?;
    match v {
        Pv::Ref(id) => {
            if !out.insert(*id) {
                return Ok(());
            }
            if let Some(revs) = all_revs.get(id) {
                for r in revs {
                    if let Pv::Arr(items) = r {
                        for item in items {
                            collect_refs_recursive(
                                Some(item),
                                all_revs,
                                out,
                                depth + 1,
                                budget,
                                member,
                            )?;
                        }
                    }
                }
            }
        }
        Pv::Arr(items) | Pv::Ambiguous(items) => {
            for item in items {
                collect_refs_recursive(Some(item), all_revs, out, depth + 1, budget, member)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) struct PageContentPlan {
    pub(crate) stream_ids: Vec<ObjId>,
    pub(crate) res_idx: Option<usize>,
}

pub(crate) struct PdfRoleAndContentPlan {
    pub(crate) embedded_file_objs: HashSet<ObjId>,
    pub(crate) non_image_role_objs: HashSet<ObjId>,
    pub(crate) resource_maps: Vec<HashMap<String, Vec<ObjId>>>,
    pub(crate) pages: Vec<PageContentPlan>,
    pub(crate) stream_res: HashMap<ObjId, usize>,
    pub(crate) stream_rev_res: HashMap<(ObjId, usize), usize>,
    pub(crate) fallback_fonts: HashMap<String, Vec<ObjId>>,
}

struct PlanBuilder<'a> {
    all_revs: &'a HashMap<ObjId, Vec<Pv>>,
    embedded_file_objs: HashSet<ObjId>,
    non_image_role_objs: HashSet<ObjId>,
    resource_maps: Vec<HashMap<String, Vec<ObjId>>>,
    indirect_res_cache: HashMap<ObjId, usize>,
    pages: Vec<PageContentPlan>,
    stream_res: HashMap<ObjId, usize>,
    stream_rev_res: HashMap<(ObjId, usize), usize>,
    fallback_fonts: HashMap<String, Vec<ObjId>>,
    member: Option<&'a str>,
}

impl<'a> PlanBuilder<'a> {
    fn intern_resources(
        &mut self,
        res_val: Option<&Pv>,
        budget: &mut PdfBudget,
    ) -> Result<Option<usize>, OutboundUploadViolation> {
        let Some(val) = res_val else {
            return Ok(None);
        };
        if let Pv::Ref(res_id) = val
            && let Some(&idx) = self.indirect_res_cache.get(res_id)
        {
            return Ok(Some(idx));
        }
        let res_dicts = resolve_dicts_checked(self.all_revs, Some(val), budget, self.member)?;
        if res_dicts.is_empty() {
            return Ok(None);
        }
        let map = build_resource_font_map(
            &res_dicts,
            self.all_revs,
            &mut self.fallback_fonts,
            budget,
            self.member,
        )?;
        let idx = self.resource_maps.len();
        self.resource_maps.push(map);
        if let Pv::Ref(res_id) = val {
            self.indirect_res_cache.insert(*res_id, idx);
        }
        Ok(Some(idx))
    }

    fn resolve_inherited_res_idx(
        &mut self,
        dict: &HashMap<String, Pv>,
        budget: &mut PdfBudget,
    ) -> Result<Option<usize>, OutboundUploadViolation> {
        if let Some(idx) = self.intern_resources(dict.get("Resources"), budget)? {
            return Ok(Some(idx));
        }
        let mut inherited_res_dicts = Vec::new();
        let mut parents =
            resolve_dicts_checked(self.all_revs, dict.get("Parent"), budget, self.member)?;
        let mut steps = 0usize;
        while let Some(p) = parents.pop() {
            steps += 1;
            if steps > 64 {
                return Err(pdf_violation(
                    "pdf_limit_exceeded",
                    self.member,
                    "PDF /Parent resource inheritance depth exceeded",
                ));
            }
            if let Some(rv) = p.get("Resources") {
                let rdicts = resolve_dicts_checked(self.all_revs, Some(rv), budget, self.member)?;
                for rd in rdicts {
                    if inherited_res_dicts.len() >= MAX_RESOLVED_DICTS {
                        return Err(pdf_violation(
                            "pdf_limit_exceeded",
                            self.member,
                            "PDF inherited /Resources fanout exceeded",
                        ));
                    }
                    inherited_res_dicts.push(rd);
                }
            } else if let Some(gp) = p.get("Parent") {
                parents.extend(resolve_dicts_checked(
                    self.all_revs,
                    Some(gp),
                    budget,
                    self.member,
                )?);
            }
        }
        if inherited_res_dicts.is_empty() {
            return Ok(None);
        }
        let map = build_resource_font_map(
            &inherited_res_dicts,
            self.all_revs,
            &mut self.fallback_fonts,
            budget,
            self.member,
        )?;
        let idx = self.resource_maps.len();
        self.resource_maps.push(map);
        Ok(Some(idx))
    }

    fn visit_value(
        &mut self,
        val: &Pv,
        depth: usize,
        budget: &mut PdfBudget,
    ) -> Result<(), OutboundUploadViolation> {
        if depth > MAX_PDF_NESTING {
            return Err(pdf_violation(
                "pdf_limit_exceeded",
                self.member,
                "PDF structure nesting depth exceeded during planning",
            ));
        }
        budget.spend(1, self.member)?;
        match val {
            Pv::Arr(items) | Pv::Ambiguous(items) => {
                for item in items {
                    self.visit_value(item, depth + 1, budget)?;
                }
            }
            Pv::Dict(d) => {
                if let Some(ef_val) = d.get("EF") {
                    let ef_dicts =
                        resolve_dicts_checked(self.all_revs, Some(ef_val), budget, self.member)?;
                    for ef in ef_dicts {
                        for v in ef.values() {
                            collect_refs_recursive(
                                Some(v),
                                self.all_revs,
                                &mut self.embedded_file_objs,
                                0,
                                budget,
                                self.member,
                            )?;
                            collect_refs_recursive(
                                Some(v),
                                self.all_revs,
                                &mut self.non_image_role_objs,
                                0,
                                budget,
                                self.member,
                            )?;
                        }
                    }
                }
                for key in [
                    "Contents",
                    "Metadata",
                    "ToUnicode",
                    "JS",
                    "OpenAction",
                    "AA",
                ] {
                    if let Some(v) = d.get(key) {
                        collect_refs_recursive(
                            Some(v),
                            self.all_revs,
                            &mut self.non_image_role_objs,
                            0,
                            budget,
                            self.member,
                        )?;
                    }
                }
                if let Some(contents_val) = d.get("Contents") {
                    let seqs = resolve_contents_sequences(
                        Some(contents_val),
                        self.all_revs,
                        0,
                        budget,
                        self.member,
                    )?;
                    if !seqs.is_empty() {
                        let res_idx = self.resolve_inherited_res_idx(d, budget)?;
                        for ids in seqs {
                            if let Some(idx) = res_idx {
                                for &sid in &ids {
                                    self.stream_res.entry(sid).or_insert(idx);
                                }
                            }
                            self.pages.push(PageContentPlan {
                                stream_ids: ids,
                                res_idx,
                            });
                        }
                    }
                }
                for v in d.values() {
                    self.visit_value(v, depth + 1, budget)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Shared bounded traversal collecting revision-complete stream roles and deduplicated shared
/// font resource maps.
pub(crate) fn build_roles_and_content_plan<'a>(
    all_revs: &'a HashMap<ObjId, Vec<Pv>>,
    all_values: &[Pv],
    trailers: &[HashMap<String, Pv>],
    stream_dicts: impl Iterator<Item = (ObjId, usize, &'a HashMap<String, Pv>)>,
    budget: &mut PdfBudget,
    member: Option<&'a str>,
) -> Result<PdfRoleAndContentPlan, OutboundUploadViolation> {
    let mut b = PlanBuilder {
        all_revs,
        embedded_file_objs: HashSet::new(),
        non_image_role_objs: HashSet::new(),
        resource_maps: Vec::new(),
        indirect_res_cache: HashMap::new(),
        pages: Vec::new(),
        stream_res: HashMap::new(),
        stream_rev_res: HashMap::new(),
        fallback_fonts: HashMap::new(),
        member,
    };
    for val in all_values {
        b.visit_value(val, 0, budget)?;
    }
    for t in trailers {
        b.visit_value(&Pv::Dict(t.clone()), 0, budget)?;
    }
    for (obj_id, raw_start, dict) in stream_dicts {
        if let Some(idx) = b.intern_resources(dict.get("Resources"), budget)? {
            budget.charge_retained(32, b.member)?;
            b.stream_rev_res.insert((obj_id, raw_start), idx);
        }
    }
    Ok(PdfRoleAndContentPlan {
        embedded_file_objs: b.embedded_file_objs,
        non_image_role_objs: b.non_image_role_objs,
        resource_maps: b.resource_maps,
        pages: b.pages,
        stream_res: b.stream_res,
        stream_rev_res: b.stream_rev_res,
        fallback_fonts: b.fallback_fonts,
    })
}
