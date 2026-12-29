//! Virtual wire encoding, timing, and alpha-to-beta queue draining.

use std::io::{self, Cursor};

use crate::arrival_us;
use crate::fed::proto::{EnvelopeKind, Frame, read_frame, write_frame};
use crate::replay::virtual_fed::model::WireTransferEvent;
use crate::replay::virtual_fed::peer::VirtualPeer;
use crate::sim_common::US_PER_SEC;

pub(crate) struct VirtualLink<'a> {
    pub(crate) bps: u64,
    pub(crate) light_us: u64,
    pub(crate) base_unix_s: u64,
    pub(crate) contact_up: bool,
    pub(crate) now_us: &'a mut u64,
    pub(crate) wire_events: &'a mut Vec<WireTransferEvent>,
}

fn encode_and_decode_frame(frame: &Frame) -> io::Result<(Vec<u8>, Frame)> {
    let mut buf = Vec::new();
    write_frame(&mut buf, frame)?;
    let mut cursor = Cursor::new(buf.as_slice());
    let decoded = read_frame(&mut cursor).map_err(|e| {
        io::Error::new(io::ErrorKind::InvalidData, format!("frame decode error: {e:?}"))
    })?;
    Ok((buf, decoded))
}

pub(crate) fn transmit_frame_virtual(
    phase: &str,
    from_id: &str,
    to: &mut VirtualPeer,
    frame: &Frame,
    link: &mut VirtualLink<'_>,
) -> io::Result<Option<Frame>> {
    let (wire_bytes, decoded_req) = encode_and_decode_frame(frame)?;
    let frame_len = wire_bytes.len() as u64;
    let tx_start_us = *link.now_us;
    let Some(arrive_us) =
        arrival_us(tx_start_us, frame_len, link.bps, link.light_us, link.contact_up)
    else {
        return Ok(None);
    };
    *link.now_us = arrive_us;
    let arrive_unix_s = link.base_unix_s + (*link.now_us / US_PER_SEC);

    let (id, frame_kind) = match &decoded_req {
        Frame::Publish(item) => (item.id.clone(), "publish".to_string()),
        Frame::Withdraw(withdrawal) => (withdrawal.id.clone(), "withdraw".to_string()),
        _ => (String::new(), "other".to_string()),
    };

    let resp = to.process_inbound_frame(from_id, decoded_req, arrive_unix_s)?;
    let (resp_bytes, decoded_resp) = encode_and_decode_frame(&resp)?;
    let resp_len = resp_bytes.len() as u64;
    let resp_arrive_us =
        arrival_us(*link.now_us, resp_len, link.bps, link.light_us, link.contact_up)
            .ok_or_else(|| io::Error::other("contact closed during response"))?;
    *link.now_us = resp_arrive_us;

    let (response_kind, response_code) = match &decoded_resp {
        Frame::Ack { .. } => ("ack".to_string(), None),
        Frame::Nack { code, .. } => ("nack".to_string(), Some(code.clone())),
        Frame::Error { code, .. } => ("error".to_string(), Some(code.clone())),
        _ => ("other".to_string(), None),
    };

    link.wire_events.push(WireTransferEvent {
        phase: phase.to_string(),
        from: from_id.to_string(),
        to: to.node_id.clone(),
        id,
        frame_kind,
        frame_bytes: frame_len,
        tx_start_us,
        arrive_us,
        response_kind,
        response_code,
        response_bytes: resp_len,
        response_arrive_us: resp_arrive_us,
    });

    Ok(Some(decoded_resp))
}

pub(crate) fn drain_alpha_to_beta(
    phase: &str,
    alpha: &mut VirtualPeer,
    beta: &mut VirtualPeer,
    link: &mut VirtualLink<'_>,
) -> io::Result<usize> {
    let mut transferred = 0usize;
    loop {
        let now_s = link.base_unix_s + (*link.now_us / US_PER_SEC);
        alpha.prune_and_commit(now_s)?;
        let Some(env) = alpha.store.peek_queue(&beta.node_id) else {
            break;
        };
        if !link.contact_up {
            // Confirm nearnet::arrival_us returns None during partition.
            let frame_bytes = env.encoded_len() as u64;
            if arrival_us(*link.now_us, frame_bytes, link.bps, link.light_us, false).is_some() {
                return Err(io::Error::other("down contact unexpectedly produced an arrival time"));
            }
            break;
        }
        let expected_kind =
            if env.is_withdraw() { EnvelopeKind::Withdraw } else { EnvelopeKind::Publish };
        let frame = env.to_frame();
        let Some(resp) = transmit_frame_virtual(phase, &alpha.node_id, beta, &frame, link)? else {
            break;
        };
        transferred += 1;

        match resp {
            Frame::Ack { id, kind } if id == env.id() && kind == expected_kind => {
                let backup = alpha.store.state.clone();
                if alpha.store.pop_matching(&beta.node_id, env.id(), env.is_withdraw()) {
                    alpha.store.state.metrics.delivered_out += 1;
                    alpha.store.commit_or_revert(backup)?;
                }
            }
            Frame::Nack { id, code, .. } if id == env.id() => {
                let permanent = matches!(
                    code.as_str(),
                    "unauthorized_route"
                        | "duplicate_replay"
                        | "withdrawn"
                        | "expired"
                        | "non_public_export"
                        | "policy_rejected"
                        | "invalid_envelope"
                        | "origin_mismatch"
                        | "identity_mismatch"
                        | "loop_detected"
                        | "unsupported_version"
                );
                let backup = alpha.store.state.clone();
                alpha.store.state.metrics.remote_nacks += 1;
                if permanent {
                    alpha.store.pop_matching(&beta.node_id, env.id(), env.is_withdraw());
                }
                alpha.store.commit_or_revert(backup)?;
                if !permanent {
                    break;
                }
            }
            _ => break,
        }
    }
    Ok(transferred)
}
