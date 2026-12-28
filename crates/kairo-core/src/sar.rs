use crate::layer1::{L1Command, L1CommandKind, L1Packet, L1Type};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MAX_START_RESENDS: u8 = 3;
const MAX_PACKET_RETRIES: u8 = 3;
const CUMULATIVE_ACK_DELAY: Duration = Duration::from_millis(20);
const CHANNEL_PB: u8 = 1;
const CHANNEL_LYRA: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SarLinkParams {
    pub tx_win: u8,
    pub send_timeout_ms: u16,
}

impl SarLinkParams {
    pub fn ble(max_write_len: usize) -> Self {
        let effective = if max_write_len == 0 || max_write_len >= 518 {
            182
        } else {
            max_write_len
        };
        let tx_win = match effective {
            0..=200 => 4,
            201..=300 => 8,
            301..=400 => 12,
            _ => 16,
        };
        let timeout_ms = ((2.0 * f64::from(tx_win) / 3.0 * 1.2 + 3.0) as u16) * 1000;
        Self {
            tx_win,
            send_timeout_ms: timeout_ms,
        }
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_millis(u64::from(self.send_timeout_ms))
    }
}

#[derive(Debug, Clone)]
struct InFlight {
    packet: L1Packet,
    deadline: Instant,
    retries: u8,
    need_retransmit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SarReceive {
    pub data: Option<usize>,
    pub handshake_complete: bool,
    pub session_reset: bool,
    pub failed: bool,
}

impl SarReceive {
    fn none() -> Self {
        Self {
            data: None,
            handshake_complete: false,
            session_reset: false,
            failed: false,
        }
    }
}

pub struct SarController {
    params: SarLinkParams,
    commands: VecDeque<Vec<u8>>,
    queued_data: VecDeque<(u8, Vec<u8>)>,
    in_flight: VecDeque<InFlight>,
    outputs: Vec<Vec<u8>>,
    next_seq: u8,
    remote_tx_win: u8,
    rx_expected: u8,
    rx_in_order_seen: bool,
    pending_ack_count: u8,
    pending_ack_seq: u8,
    pending_ack_since: Option<Instant>,
    handshake_complete: bool,
    start_deadline: Option<Instant>,
    start_resends: u8,
    handshake_failed: bool,
    needs_restart: bool,
}

impl SarController {
    pub fn new(params: SarLinkParams, now: Instant) -> Self {
        let mut controller = Self {
            params,
            commands: VecDeque::new(),
            queued_data: VecDeque::new(),
            in_flight: VecDeque::new(),
            outputs: Vec::new(),
            next_seq: 0,
            remote_tx_win: params.tx_win,
            rx_expected: 0,
            rx_in_order_seen: false,
            pending_ack_count: 0,
            pending_ack_seq: 0,
            pending_ack_since: None,
            handshake_complete: false,
            start_deadline: None,
            start_resends: 0,
            handshake_failed: false,
            needs_restart: false,
        };
        controller.queue_start_request(now);
        controller.pump(now);
        controller
    }

    pub fn link_params(&self) -> SarLinkParams {
        self.params
    }

    pub fn is_handshake_complete(&self) -> bool {
        self.handshake_complete
    }

    pub fn is_handshake_failed(&self) -> bool {
        self.handshake_failed
    }

    /// Earliest instant at which `tick` has protocol work to do. The host uses
    /// this to sleep instead of polling at a fixed interval.
    pub fn next_deadline(&self) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut consider = |deadline: Option<Instant>| {
            if let Some(deadline) = deadline {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        };
        if !self.handshake_complete && !self.handshake_failed {
            consider(self.start_deadline);
        }
        if let Some(started) = self.pending_ack_since {
            consider(Some(started + CUMULATIVE_ACK_DELAY));
        }
        if let Some(front) = self.in_flight.front() {
            if !front.need_retransmit {
                consider(Some(front.deadline));
            }
        }
        next
    }

    pub fn drain_outgoing(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.outputs)
    }

    /// Number of SAR payloads still queued or waiting for an ACK. Used by
    /// bulk transfers (watchface upload) to bound the amount queued.
    pub fn pending_packets(&self) -> usize {
        self.queued_data.len() + self.in_flight.len() + self.commands.len()
    }

    pub fn enqueue(&mut self, payload: Vec<u8>, now: Instant) -> u8 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.queued_data.push_back((seq, payload));
        self.pump(now);
        seq
    }

    pub fn receive(&mut self, packet: &L1Packet, now: Instant) -> SarReceive {
        let mut result = SarReceive::none();
        match packet.kind {
            L1Type::Ack => {
                self.ack_through(packet.seq);
            }
            L1Type::Nak => {
                self.ack_through(packet.seq.wrapping_sub(1));
                if self.mark_retransmit_from(packet.seq) {
                    if self.retries_exceeded() {
                        self.restart_session(now);
                        result.session_reset = true;
                    }
                }
            }
            L1Type::Cmd => {
                let Ok(command) = L1Command::decode(&packet.payload) else {
                    return result;
                };
                match command.kind {
                    L1CommandKind::StartRsp => {
                        if !self.handshake_complete {
                            if let Some(window) = command.tx_window_value() {
                                self.remote_tx_win = window;
                            }
                            self.handshake_complete = true;
                            self.handshake_failed = false;
                            self.start_deadline = None;
                            result.handshake_complete = true;
                            self.pump(now);
                        }
                    }
                    L1CommandKind::StartReq => {
                        result.session_reset = self.handshake_complete;
                        self.reset_sequence_state();
                        if let Some(window) = command.tx_window_value() {
                            self.remote_tx_win = window;
                        }
                        self.handshake_complete = true;
                        result.handshake_complete = true;
                        self.handshake_failed = false;
                        self.start_deadline = None;
                        self.commands
                            .push_front(self.build_start_command(L1CommandKind::StartRsp));
                        self.pump(now);
                    }
                    _ => {}
                }
            }
            L1Type::Data => {
                if !self.handshake_complete {
                    return result;
                }
                if packet.frx {
                    result.data = Some(packet.payload.len());
                    return result;
                }
                if packet.seq != self.rx_expected {
                    let ahead = packet.seq.wrapping_sub(self.rx_expected) < 128;
                    if ahead {
                        self.queue_packet(L1Packet::new(
                            L1Type::Nak,
                            false,
                            self.rx_expected,
                            Vec::new(),
                        ));
                    } else if self.rx_in_order_seen {
                        self.queue_packet(L1Packet::new(
                            L1Type::Ack,
                            false,
                            self.rx_expected.wrapping_sub(1),
                            Vec::new(),
                        ));
                    }
                    self.pump(now);
                    return result;
                }

                self.rx_expected = self.rx_expected.wrapping_add(1);
                self.rx_in_order_seen = true;
                result.data = Some(packet.payload.len());

                let channel = packet.payload.first().copied();
                let threshold = (u16::from(self.remote_tx_win) * 2 / 3).max(1) as u8;
                let immediate = matches!(channel, Some(CHANNEL_PB | CHANNEL_LYRA))
                    || self.pending_ack_count.saturating_add(1) >= threshold;
                if immediate {
                    self.flush_pending_ack();
                    self.queue_packet(L1Packet::new(L1Type::Ack, false, packet.seq, Vec::new()));
                } else {
                    self.pending_ack_count = self.pending_ack_count.saturating_add(1);
                    self.pending_ack_seq = packet.seq;
                    if self.pending_ack_since.is_none() {
                        self.pending_ack_since = Some(now);
                    }
                }
                self.pump(now);
            }
        }
        self.pump(now);
        result
    }

    pub fn tick(&mut self, now: Instant) -> SarReceive {
        let mut result = SarReceive::none();

        if !self.handshake_complete && !self.handshake_failed {
            if self.start_deadline.is_some_and(|deadline| now >= deadline) {
                if self.start_resends < MAX_START_RESENDS {
                    self.start_resends += 1;
                    self.queue_start_request(now);
                } else {
                    self.handshake_failed = true;
                    self.start_deadline = None;
                    result.failed = true;
                }
            }
        }

        if self
            .pending_ack_since
            .is_some_and(|started| now.duration_since(started) >= CUMULATIVE_ACK_DELAY)
        {
            let seq = self.pending_ack_seq;
            self.flush_pending_ack();
            self.queue_packet(L1Packet::new(L1Type::Ack, false, seq, Vec::new()));
        }

        if self
            .in_flight
            .front()
            .is_some_and(|item| !item.need_retransmit && now >= item.deadline)
        {
            if self.retries_exceeded() {
                self.restart_session(now);
                result.session_reset = true;
            } else {
                let base_seq = self
                    .in_flight
                    .front()
                    .map(|item| item.packet.seq)
                    .unwrap_or(0);
                if let Some(base) = self.in_flight.front_mut() {
                    base.retries = base.retries.saturating_add(1);
                }
                for item in &mut self.in_flight {
                    if !Self::seq_le(item.packet.seq, base_seq.wrapping_sub(1)) {
                        item.need_retransmit = true;
                    }
                }
            }
        }

        self.pump(now);
        result
    }

    fn queue_start_request(&mut self, now: Instant) {
        self.commands
            .push_back(self.build_start_command(L1CommandKind::StartReq));
        self.start_deadline = Some(now + self.params.timeout());
    }

    fn build_start_command(&self, kind: L1CommandKind) -> Vec<u8> {
        L1Command::new(kind)
            .version(1, 0, 0)
            .mps(64512)
            .tx_window(self.params.tx_win)
            .send_timeout_ms(self.params.send_timeout_ms)
            .encode()
    }

    fn reset_sequence_state(&mut self) {
        self.in_flight.clear();
        self.queued_data.clear();
        self.next_seq = 0;
        self.rx_expected = 0;
        self.rx_in_order_seen = false;
        self.pending_ack_count = 0;
        self.pending_ack_since = None;
        self.needs_restart = false;
    }

    fn restart_session(&mut self, now: Instant) {
        self.reset_sequence_state();
        self.handshake_complete = false;
        self.handshake_failed = false;
        self.start_resends = 0;
        self.queue_start_request(now);
    }

    fn queue_packet(&mut self, packet: L1Packet) {
        self.outputs.push(packet.encode());
    }

    fn flush_pending_ack(&mut self) {
        self.pending_ack_count = 0;
        self.pending_ack_since = None;
    }

    fn ack_through(&mut self, seq: u8) {
        while self
            .in_flight
            .front()
            .is_some_and(|item| Self::seq_le(item.packet.seq, seq))
        {
            self.in_flight.pop_front();
        }
    }

    fn mark_retransmit_from(&mut self, seq: u8) -> bool {
        let Some(base) = self.in_flight.front() else {
            return false;
        };
        if Self::seq_le(seq, base.packet.seq) {
            if let Some(front) = self.in_flight.front_mut() {
                front.retries = front.retries.saturating_add(1);
            }
        }
        for item in &mut self.in_flight {
            if Self::seq_le(seq, item.packet.seq) {
                item.need_retransmit = true;
            }
        }
        true
    }

    fn retries_exceeded(&self) -> bool {
        self.in_flight
            .front()
            .is_some_and(|item| item.retries >= MAX_PACKET_RETRIES)
    }

    fn pump(&mut self, now: Instant) {
        while let Some(command) = self.commands.pop_front() {
            self.queue_packet(L1Packet::new(L1Type::Cmd, false, 0, command));
        }
        if !self.handshake_complete {
            return;
        }

        let deadline = now + self.params.timeout();
        for item in &mut self.in_flight {
            if item.need_retransmit {
                item.need_retransmit = false;
                item.deadline = deadline;
                self.outputs.push(item.packet.encode());
            }
        }

        let window = usize::from(self.params.tx_win.max(1));
        while self.in_flight.len() < window {
            let Some((seq, payload)) = self.queued_data.pop_front() else {
                break;
            };
            let packet = L1Packet::new(L1Type::Data, false, seq, payload);
            self.outputs.push(packet.encode());
            self.in_flight.push_back(InFlight {
                packet,
                deadline,
                retries: 0,
                need_retransmit: false,
            });
        }
    }

    fn seq_le(a: u8, b: u8) -> bool {
        b.wrapping_sub(a) < 128
    }
}

pub fn split_frame_stream(frames: &[Vec<u8>], max_write_len: usize) -> Vec<Vec<u8>> {
    let chunk_size = max_write_len.max(1);
    let mut chunks = Vec::new();
    for frame in frames {
        if frame.len() <= chunk_size {
            chunks.push(frame.clone());
        } else {
            chunks.extend(frame.chunks(chunk_size).map(|chunk| chunk.to_vec()));
        }
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(bytes: Vec<u8>) -> L1Packet {
        L1Packet::decode(&bytes).unwrap()
    }

    fn start_rsp() -> L1Packet {
        L1Packet::new(
            L1Type::Cmd,
            false,
            0,
            L1Command::new(L1CommandKind::StartRsp)
                .version(1, 0, 0)
                .mps(64512)
                .tx_window(4)
                .send_timeout_ms(6000)
                .encode(),
        )
    }

    #[test]
    fn ble_link_params_follow_mtu_tiers() {
        assert_eq!(
            SarLinkParams::ble(182),
            SarLinkParams {
                tx_win: 4,
                send_timeout_ms: 6000
            }
        );
        assert_eq!(SarLinkParams::ble(244).tx_win, 8);
        assert_eq!(SarLinkParams::ble(400).tx_win, 12);
        assert_eq!(SarLinkParams::ble(512).tx_win, 16);
        assert_eq!(SarLinkParams::ble(0), SarLinkParams::ble(182));
        assert_eq!(SarLinkParams::ble(600), SarLinkParams::ble(182));
    }

    #[test]
    fn handshake_then_data_is_acked_and_window_advances() {
        let now = Instant::now();
        let mut sar = SarController::new(SarLinkParams::ble(244), now);
        let first = sar.drain_outgoing();
        assert_eq!(first.len(), 1);
        assert_eq!(packet(first[0].clone()).kind, L1Type::Cmd);

        sar.receive(&start_rsp(), now);
        sar.drain_outgoing();
        sar.enqueue(vec![1, 0xaa], now);
        let out = sar.drain_outgoing();
        assert_eq!(out.len(), 1);
        let l1 = packet(out[0].clone());
        assert_eq!(l1.kind, L1Type::Data);
        assert_eq!(l1.seq, 0);

        sar.receive(&L1Packet::new(L1Type::Ack, false, 0, vec![]), now);
        assert!(sar.in_flight.is_empty());
    }

    #[test]
    fn receiver_reassembles_in_order_and_sends_acks() {
        let now = Instant::now();
        let mut sar = SarController::new(SarLinkParams::ble(182), now);
        sar.drain_outgoing();
        sar.receive(&start_rsp(), now);
        sar.drain_outgoing();
        let result = sar.receive(&L1Packet::new(L1Type::Data, false, 0, vec![1, 2, 3]), now);
        assert_eq!(result.data, Some(3));
        let ack = packet(sar.drain_outgoing().remove(0));
        assert_eq!(ack.kind, L1Type::Ack);
        assert_eq!(ack.seq, 0);
    }

    #[test]
    fn nak_retransmits_from_requested_sequence() {
        let now = Instant::now();
        let mut sar = SarController::new(SarLinkParams::ble(244), now);
        sar.drain_outgoing();
        sar.receive(&start_rsp(), now);
        sar.drain_outgoing();
        sar.enqueue(vec![1], now);
        sar.enqueue(vec![1], now);
        sar.drain_outgoing();

        sar.receive(&L1Packet::new(L1Type::Nak, false, 0, vec![]), now);
        let out = sar.drain_outgoing();
        assert_eq!(out.len(), 2);
        assert_eq!(packet(out[0].clone()).seq, 0);
        assert_eq!(packet(out[1].clone()).seq, 1);
    }

    #[test]
    fn nak_retransmits_gap_before_sending_new_window_data() {
        let now = Instant::now();
        let mut sar = SarController::new(
            SarLinkParams {
                tx_win: 2,
                send_timeout_ms: 6000,
            },
            now,
        );
        sar.drain_outgoing();
        sar.receive(&start_rsp(), now);
        sar.drain_outgoing();
        sar.enqueue(vec![0], now);
        sar.enqueue(vec![1], now);
        sar.enqueue(vec![2], now);
        sar.drain_outgoing();

        sar.receive(&L1Packet::new(L1Type::Nak, false, 1, vec![]), now);
        let out = sar.drain_outgoing();
        assert_eq!(out.len(), 2);
        assert_eq!(packet(out[0].clone()).seq, 1);
        assert_eq!(packet(out[1].clone()).seq, 2);
    }

    #[test]
    fn delayed_ack_fires_on_tick_deadline() {
        let now = Instant::now();
        let mut sar = SarController::new(SarLinkParams::ble(182), now);
        sar.drain_outgoing();
        sar.receive(&start_rsp(), now);
        sar.drain_outgoing();
        // Channel 2 is neither PB nor LYRA and one packet is below the window threshold.
        let result = sar.receive(&L1Packet::new(L1Type::Data, false, 0, vec![2, 0xaa]), now);
        assert_eq!(result.data, Some(2));
        assert!(sar.drain_outgoing().is_empty());
        assert_eq!(sar.next_deadline(), Some(now + CUMULATIVE_ACK_DELAY));

        sar.tick(now + CUMULATIVE_ACK_DELAY - Duration::from_millis(1));
        assert!(sar.drain_outgoing().is_empty());
        sar.tick(now + CUMULATIVE_ACK_DELAY);
        let ack = packet(sar.drain_outgoing().remove(0));
        assert_eq!(ack.kind, L1Type::Ack);
        assert_eq!(ack.seq, 0);
    }

    #[test]
    fn timeout_retransmits_window() {
        let now = Instant::now();
        let mut sar = SarController::new(SarLinkParams::ble(182), now);
        sar.drain_outgoing();
        sar.receive(&start_rsp(), now);
        sar.drain_outgoing();
        sar.enqueue(vec![1], now);
        sar.drain_outgoing();

        sar.tick(now + Duration::from_secs(6));
        let out = sar.drain_outgoing();
        assert_eq!(out.len(), 1);
        assert_eq!(packet(out[0].clone()).seq, 0);
    }

    #[test]
    fn splits_large_l1_frame_to_ble_write_limit() {
        let frame = L1Packet::new(L1Type::Data, false, 0, vec![9; 500]).encode();
        let chunks = split_frame_stream(&[frame.clone()], 244);
        assert_eq!(
            chunks.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![244, 244, 20]
        );
        assert_eq!(chunks.concat(), frame);
    }
}
