//! Directed link expansion, geometric visibility, outage segmentation, and contact planning.

use crate::orbit::kepler::EphemerisModel;
use crate::orbit::schema::{ContactWindow, LinkDownInterval, LinkSpec, OutageSpec, Scenario};
use crate::sim_common::US_PER_SEC;

const MICROS_PER_SEC_F64: f64 = US_PER_SEC as f64;
const REFINE_STOP_US: u64 = 100_000;
const MIN_EFFECTIVE_BPS: u64 = 1_000;
const RANGE_SCALE_MIN: f64 = 0.01;
const RANGE_SCALE_MAX: f64 = 4.0;
const PER_MILLE_SCALE: u128 = 1_000;

#[derive(Debug, Clone)]
pub struct DirectedLink {
    pub link_id: String,
    pub from: String,
    pub to: String,
    pub bps: u64,
    pub max_range_km: Option<f64>,
    pub min_elevation_deg: f64,
    pub reference_distance_km: Option<f64>,
    pub min_bps: Option<u64>,
    pub acquisition_us: u64,
    pub overhead_per_mille: u64,
}

pub(crate) type ContactPlan = (Vec<DirectedLink>, Vec<ContactWindow>, Vec<LinkDownInterval>);

#[derive(Debug, Clone)]
struct LinkOutage {
    start_us: u64,
    end_us: u64,
    reason: String,
}

pub fn expand_directed_links(links: &[LinkSpec]) -> Vec<DirectedLink> {
    let mut out = Vec::new();
    for l in links {
        let forward = DirectedLink {
            link_id: l.id.clone(),
            from: l.from.clone(),
            to: l.to.clone(),
            bps: l.bps,
            max_range_km: l.max_range_km,
            min_elevation_deg: l.min_elevation_deg,
            reference_distance_km: l.reference_distance_km,
            min_bps: l.min_bps,
            acquisition_us: l.acquisition_us,
            overhead_per_mille: l.overhead_per_mille,
        };
        if l.bidirectional {
            let mut reverse = forward.clone();
            std::mem::swap(&mut reverse.from, &mut reverse.to);
            out.push(forward);
            out.push(reverse);
        } else {
            out.push(forward);
        }
    }
    out
}

pub fn effective_bps(link: &DirectedLink, distance_km: f64) -> u64 {
    let raw = if let Some(ref_d) = link.reference_distance_km
        && ref_d > 0.0
        && distance_km > 0.0
    {
        let scale = (ref_d / distance_km).powi(2).clamp(RANGE_SCALE_MIN, RANGE_SCALE_MAX);
        let scaled = (link.bps as f64 * scale).round() as u64;
        let floor = link.min_bps.unwrap_or_else(|| MIN_EFFECTIVE_BPS.min(link.bps));
        scaled.max(floor)
    } else {
        link.bps
    };
    (u128::from(raw) * PER_MILLE_SCALE / (PER_MILLE_SCALE + u128::from(link.overhead_per_mille)))
        as u64
}

fn outage_bounds(o: &OutageSpec) -> (u64, u64) {
    (
        (o.start_s.max(0.0) * MICROS_PER_SEC_F64).round() as u64,
        (o.end_s.max(0.0) * MICROS_PER_SEC_F64).round() as u64,
    )
}

fn parse_link_outages(scenario: &Scenario, link_id: &str) -> Vec<LinkOutage> {
    scenario
        .outages
        .iter()
        .filter(|o| o.link_id == link_id)
        .map(|o| {
            let (start_us, end_us) = outage_bounds(o);
            LinkOutage { start_us, end_us, reason: o.reason.clone() }
        })
        .collect()
}

fn down_interval(
    link: &DirectedLink,
    start_us: u64,
    end_us: u64,
    reason: String,
) -> LinkDownInterval {
    LinkDownInterval {
        link_id: link.link_id.clone(),
        from: link.from.clone(),
        to: link.to.clone(),
        start_us,
        end_us,
        reason,
    }
}

/// Evaluate link status including geometric LOS and injected outages at t_us.
fn link_down_reason(
    ephem: &EphemerisModel,
    link: &DirectedLink,
    outages: &[LinkOutage],
    t_us: u64,
) -> Result<(f64, u64, Option<String>), String> {
    let t_s = t_us as f64 / MICROS_PER_SEC_F64;
    let (dist, light_us, geo_reason) =
        ephem.evaluate_los(&link.from, &link.to, t_s, link.max_range_km, link.min_elevation_deg)?;
    for outage in outages {
        if t_us >= outage.start_us && t_us < outage.end_us {
            return Ok((dist, light_us, Some(format!("outage:{}", outage.reason))));
        }
    }
    Ok((dist, light_us, geo_reason.map(|reason| reason.to_string())))
}

/// Compute total downtime (in microseconds) for one directed link by taking the union
/// of all overlapping `LinkDownInterval` reason layers (e.g. horizon + scheduled outage).
#[cfg(test)]
pub(crate) fn union_downtime_us(intervals: &[LinkDownInterval], link_id: &str, from: &str) -> u64 {
    let mut spans: Vec<(u64, u64)> = intervals
        .iter()
        .filter(|iv| iv.link_id == link_id && iv.from == from && iv.end_us > iv.start_us)
        .map(|iv| (iv.start_us, iv.end_us))
        .collect();
    if spans.is_empty() {
        return 0;
    }
    spans.sort_unstable();
    let mut total = 0u64;
    let (mut cur_s, mut cur_e) = spans[0];
    for (s, e) in spans.into_iter().skip(1) {
        if s <= cur_e {
            cur_e = cur_e.max(e);
        } else {
            total += cur_e - cur_s;
            cur_s = s;
            cur_e = e;
        }
    }
    total + (cur_e - cur_s)
}

/// Refine a geometric transition between lo and hi where up(lo) != up(hi).
/// Halve the bracket to the same tolerance for every coarse step size.
fn refine_transition(
    ephem: &EphemerisModel,
    link: &DirectedLink,
    mut lo: u64,
    mut hi: u64,
    lo_is_up: bool,
) -> Result<u64, String> {
    while hi.saturating_sub(lo) > REFINE_STOP_US {
        let mid = lo + (hi - lo) / 2;
        let t_s = mid as f64 / MICROS_PER_SEC_F64;
        let (_, _, reason) = ephem.evaluate_los(
            &link.from,
            &link.to,
            t_s,
            link.max_range_km,
            link.min_elevation_deg,
        )?;
        let mid_up = reason.is_none();
        if mid_up == lo_is_up {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(hi)
}

/// Build time-dependent contact plan and down intervals for all directed links in the scenario.
pub fn build_contact_plan(
    scenario: &Scenario,
    ephem: &EphemerisModel,
) -> Result<ContactPlan, String> {
    let directed = expand_directed_links(&scenario.links);
    let duration_us = scenario.duration_s.saturating_mul(US_PER_SEC);
    let step_us = scenario.contact_step_s.max(1).saturating_mul(US_PER_SEC);

    let mut contacts = Vec::new();
    let mut down_intervals = Vec::new();
    let mut next_contact_id: usize = 0;

    for link in &directed {
        let link_outages = parse_link_outages(scenario, &link.link_id);

        // 1. Collect geometric UP/DOWN segments first
        let mut geo_up_segments: Vec<(u64, u64)> = Vec::new();
        let mut geo_down_segments: Vec<(u64, u64, String)> = Vec::new();

        let mut prev_t = 0u64;
        let (_, _, prev_reason) = ephem.evaluate_los(
            &link.from,
            &link.to,
            0.0,
            link.max_range_km,
            link.min_elevation_deg,
        )?;
        let mut seg_start = 0u64;
        let mut cur_reason = prev_reason;

        while prev_t < duration_us {
            let next_t = prev_t.saturating_add(step_us).min(duration_us);
            let (_, _, next_reason) = ephem.evaluate_los(
                &link.from,
                &link.to,
                next_t as f64 / MICROS_PER_SEC_F64,
                link.max_range_km,
                link.min_elevation_deg,
            )?;

            if cur_reason.is_none() != next_reason.is_none() {
                let boundary =
                    refine_transition(ephem, link, prev_t, next_t, cur_reason.is_none())?;
                if cur_reason.is_none() {
                    if boundary > seg_start {
                        geo_up_segments.push((seg_start, boundary));
                    }
                } else if let Some(r) = &cur_reason
                    && boundary > seg_start
                {
                    geo_down_segments.push((seg_start, boundary, r.to_string()));
                }
                seg_start = boundary;
                cur_reason = next_reason;
            } else if cur_reason != next_reason {
                // Both down, different reason
                if let Some(r) = &cur_reason
                    && next_t > seg_start
                {
                    geo_down_segments.push((seg_start, next_t, r.to_string()));
                }
                seg_start = next_t;
                cur_reason = next_reason;
            }
            prev_t = next_t;
        }
        if duration_us > seg_start {
            if cur_reason.is_none() {
                geo_up_segments.push((seg_start, duration_us));
            } else if let Some(r) = cur_reason {
                geo_down_segments.push((seg_start, duration_us, r.to_string()));
            }
        }

        // 2. Subtract injected outages from geometric UP segments.
        //    Reason layers (scheduled outages and geometric horizon/occlusion intervals) are
        //    both preserved in `down_intervals` and may overlap; compute total downtime via
        //    `union_downtime_us`.
        let mut final_up: Vec<(u64, u64)> = geo_up_segments;
        for outage in &link_outages {
            let os = outage.start_us.min(duration_us);
            let oe = outage.end_us.min(duration_us);
            if oe <= os {
                continue;
            }
            down_intervals.push(down_interval(link, os, oe, format!("outage:{}", outage.reason)));

            let mut split_up = Vec::with_capacity(final_up.len() + 1);
            for (s, e) in final_up {
                if oe <= s || os >= e {
                    split_up.push((s, e));
                } else {
                    if os > s {
                        split_up.push((s, os));
                    }
                    if oe < e {
                        split_up.push((oe, e));
                    }
                }
            }
            final_up = split_up;
        }

        for (s, e, reason) in geo_down_segments {
            down_intervals.push(down_interval(link, s, e, reason));
        }

        for (start, e) in final_up {
            let s = start.saturating_add(link.acquisition_us).min(e);
            if s > start {
                down_intervals.push(down_interval(link, start, s, "acquisition".into()));
            }
            if e <= s {
                continue;
            }
            let mid = s + (e - s) / 2;
            let (_, light_start, _) = link_down_reason(ephem, link, &[], s)?;
            let (dist_mid, light_mid, _) = link_down_reason(ephem, link, &[], mid)?;
            let (_, light_end, _) = link_down_reason(ephem, link, &[], e)?;
            let bps = effective_bps(link, dist_mid);
            if bps == 0 {
                down_intervals.push(down_interval(link, s, e, "zero_payload_rate".into()));
                continue;
            }

            contacts.push(ContactWindow {
                id: next_contact_id,
                link_id: link.link_id.clone(),
                from: link.from.clone(),
                to: link.to.clone(),
                start_us: s,
                end_us: e,
                bps,
                light_us_start: light_start,
                light_us_mid: light_mid,
                light_us_end: light_end,
                distance_km_mid: dist_mid,
            });
            next_contact_id += 1;
        }
    }

    contacts.sort_by_key(|c| (c.start_us, c.id));
    down_intervals
        .sort_by(|a, b| a.start_us.cmp(&b.start_us).then_with(|| a.link_id.cmp(&b.link_id)));

    Ok((directed, contacts, down_intervals))
}
