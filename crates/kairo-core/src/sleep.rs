use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;

pub const RECORD_SIZE: usize = 40;
pub const RECORD_VERSION: u8 = 1;
pub const MAX_STAGE_SLOTS: u16 = 1800;
pub const SLOT_DURATION_MS: u64 = 30_000;
pub const MAX_FINAL_INTERVALS: u16 = 120;
pub const UNIX_MIN_MS: u64 = 1_577_836_800_000;
pub const UNIX_MAX_MS: u64 = 4_102_444_800_000;

const STAGE_KIND_STAGE: u8 = 1;
const STAGE_KIND_END: u8 = 2;
const STAGE_FLAG_BACKFILL: u8 = 1;
const FINAL_KIND_BEGIN: u8 = 1;
const FINAL_KIND_INTERVAL: u8 = 2;
const FINAL_KIND_COMMIT: u8 = 3;
const NO_STAGE: u8 = 0xff;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SleepError {
    InvalidPayloadLength(usize),
    InvalidRecordLength(usize),
    UnsupportedVersion(u8),
    InvalidKind {
        record: &'static str,
        kind: u8,
    },
    InvalidStage(u8),
    UnsupportedFlags {
        record: &'static str,
        flags: u8,
    },
    NonZeroReserved {
        record: &'static str,
        field: &'static str,
    },
    InvalidSessionId,
    InvalidRevision,
    InvalidCount(u16),
    InvalidIntervalIndex(u16),
    InvalidSlotIndex(u16),
    InvalidTimestamp,
    InvalidIntervalRange,
    UnknownVirtualTopic(u8),
    StageSessionMismatch {
        expected: Option<u64>,
        actual: u64,
    },
    StageAfterSessionEnd(u64),
    UnknownStageSession(u64),
    NoActiveFinalSnapshot,
    FinalSnapshotMismatch(&'static str),
    UnexpectedIntervalIndex {
        expected: usize,
        actual: u16,
    },
    NonMonotonicIntervals,
    FinalCountMismatch {
        expected: u16,
        actual: usize,
    },
    StaleRevision {
        session_id: u64,
        revision: u32,
        committed: u32,
    },
    RevisionConflict {
        session_id: u64,
        revision: u32,
    },
}

impl fmt::Display for SleepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPayloadLength(len) => {
                write!(
                    f,
                    "sleep payload length {len} is not a non-zero multiple of 40"
                )
            }
            Self::InvalidRecordLength(len) => {
                write!(f, "sleep record length {len} is not 40 bytes")
            }
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported sleep record version {version}")
            }
            Self::InvalidKind { record, kind } => {
                write!(f, "invalid {record} record kind {kind}")
            }
            Self::InvalidStage(stage) => write!(f, "invalid sleep stage code {stage}"),
            Self::UnsupportedFlags { record, flags } => {
                write!(f, "unsupported {record} flags {flags:#04x}")
            }
            Self::NonZeroReserved { record, field } => {
                write!(f, "{record} reserved field {field} is non-zero")
            }
            Self::InvalidSessionId => write!(f, "sleep session_id must be non-zero"),
            Self::InvalidRevision => write!(f, "sleep final revision must be non-zero"),
            Self::InvalidCount(count) => write!(f, "invalid final interval count {count}"),
            Self::InvalidIntervalIndex(index) => {
                write!(f, "invalid final interval index {index}")
            }
            Self::InvalidSlotIndex(index) => {
                write!(f, "invalid stage slot index {index}")
            }
            Self::InvalidTimestamp => write!(f, "sleep timestamp is outside the v1 UTC range"),
            Self::InvalidIntervalRange => write!(f, "sleep interval start/end range is invalid"),
            Self::UnknownVirtualTopic(topic_id) => {
                write!(f, "unknown Canopus virtual sleep topic {topic_id:#04x}")
            }
            Self::StageSessionMismatch { expected, actual } => {
                write!(
                    f,
                    "stage session mismatch: expected {expected:?}, got {actual}"
                )
            }
            Self::StageAfterSessionEnd(session_id) => {
                write!(
                    f,
                    "received STAGE after SESSION_END for session {session_id}"
                )
            }
            Self::UnknownStageSession(session_id) => {
                write!(f, "SESSION_END for unknown session {session_id}")
            }
            Self::NoActiveFinalSnapshot => {
                write!(f, "received final sleep record without an active BEGIN")
            }
            Self::FinalSnapshotMismatch(field) => {
                write!(f, "final sleep snapshot mismatch in {field}")
            }
            Self::UnexpectedIntervalIndex { expected, actual } => {
                write!(f, "expected final interval {expected}, got {actual}")
            }
            Self::NonMonotonicIntervals => {
                write!(f, "final sleep intervals are out of order or overlap")
            }
            Self::FinalCountMismatch { expected, actual } => {
                write!(
                    f,
                    "final sleep count mismatch: expected {expected}, got {actual}"
                )
            }
            Self::StaleRevision {
                session_id,
                revision,
                committed,
            } => write!(
                f,
                "stale sleep revision {revision} for session {session_id}; committed {committed}"
            ),
            Self::RevisionConflict {
                session_id,
                revision,
            } => write!(
                f,
                "conflicting content for committed sleep session {session_id} revision {revision}"
            ),
        }
    }
}

impl std::error::Error for SleepError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SleepStage {
    Awake,
    Light,
    Deep,
    Rem,
}

impl SleepStage {
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Awake),
            1 => Some(Self::Light),
            2 => Some(Self::Deep),
            3 => Some(Self::Rem),
            _ => None,
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Awake => 0,
            Self::Light => 1,
            Self::Deep => 2,
            Self::Rem => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageRecord {
    Stage {
        sequence: u32,
        session_id: u64,
        slot_index: u16,
        slot_start_unix_ms: u64,
        observed_unix_ms: u64,
        stage: SleepStage,
        backfill: bool,
    },
    SessionEnd {
        sequence: u32,
        session_id: u64,
        observed_unix_ms: u64,
    },
}

impl StageRecord {
    pub fn parse(record: &[u8]) -> Result<Self, SleepError> {
        if record.len() != RECORD_SIZE {
            return Err(SleepError::InvalidRecordLength(record.len()));
        }
        let version = record[0];
        if version != RECORD_VERSION {
            return Err(SleepError::UnsupportedVersion(version));
        }
        let kind = record[1];
        let stage_code = record[2];
        let flags = record[3];
        let sequence = read_u32(record, 4);
        let session_id = read_u64(record, 8);
        let slot_index = read_u16(record, 16);
        let reserved0 = read_u16(record, 18);
        let reserved1 = read_u32(record, 20);
        let slot_start_unix_ms = read_u64(record, 24);
        let observed_unix_ms = read_u64(record, 32);
        if session_id == 0 {
            return Err(SleepError::InvalidSessionId);
        }
        match kind {
            STAGE_KIND_STAGE => {
                if flags & !STAGE_FLAG_BACKFILL != 0 {
                    return Err(SleepError::UnsupportedFlags {
                        record: "stage STAGE",
                        flags,
                    });
                }
                let stage = SleepStage::from_code(stage_code)
                    .ok_or(SleepError::InvalidStage(stage_code))?;
                if slot_index >= MAX_STAGE_SLOTS {
                    return Err(SleepError::InvalidSlotIndex(slot_index));
                }
                if reserved0 != 0 {
                    return Err(SleepError::NonZeroReserved {
                        record: "stage STAGE",
                        field: "reserved0",
                    });
                }
                if reserved1 != 0 {
                    return Err(SleepError::NonZeroReserved {
                        record: "stage STAGE",
                        field: "reserved1",
                    });
                }
                let slot_end = slot_start_unix_ms.saturating_add(SLOT_DURATION_MS);
                if !valid_utc_range(slot_start_unix_ms, slot_end)
                    || !validate_utc_ms(observed_unix_ms)
                {
                    return Err(SleepError::InvalidTimestamp);
                }
                Ok(Self::Stage {
                    sequence,
                    session_id,
                    slot_index,
                    slot_start_unix_ms,
                    observed_unix_ms,
                    stage,
                    backfill: flags & STAGE_FLAG_BACKFILL != 0,
                })
            }
            STAGE_KIND_END => {
                if flags != 0 {
                    return Err(SleepError::UnsupportedFlags {
                        record: "stage SESSION_END",
                        flags,
                    });
                }
                if stage_code != NO_STAGE {
                    return Err(SleepError::InvalidStage(stage_code));
                }
                if slot_index != 0 {
                    return Err(SleepError::InvalidSlotIndex(slot_index));
                }
                if reserved0 != 0 {
                    return Err(SleepError::NonZeroReserved {
                        record: "stage SESSION_END",
                        field: "reserved0",
                    });
                }
                if reserved1 != 0 {
                    return Err(SleepError::NonZeroReserved {
                        record: "stage SESSION_END",
                        field: "reserved1",
                    });
                }
                if slot_start_unix_ms != 0 {
                    return Err(SleepError::NonZeroReserved {
                        record: "stage SESSION_END",
                        field: "slot_start_unix_ms",
                    });
                }
                if !validate_utc_ms(observed_unix_ms) {
                    return Err(SleepError::InvalidTimestamp);
                }
                Ok(Self::SessionEnd {
                    sequence,
                    session_id,
                    observed_unix_ms,
                })
            }
            _ => Err(SleepError::InvalidKind {
                record: "stage",
                kind,
            }),
        }
    }

    pub fn encode(&self) -> [u8; RECORD_SIZE] {
        let mut out = [0u8; RECORD_SIZE];
        out[0] = RECORD_VERSION;
        match self {
            Self::Stage {
                sequence,
                session_id,
                slot_index,
                slot_start_unix_ms,
                observed_unix_ms,
                stage,
                backfill,
            } => {
                out[1] = STAGE_KIND_STAGE;
                out[2] = stage.code();
                out[3] = if *backfill { STAGE_FLAG_BACKFILL } else { 0 };
                write_u32(&mut out, 4, *sequence);
                write_u64(&mut out, 8, *session_id);
                write_u16(&mut out, 16, *slot_index);
                write_u64(&mut out, 24, *slot_start_unix_ms);
                write_u64(&mut out, 32, *observed_unix_ms);
            }
            Self::SessionEnd {
                sequence,
                session_id,
                observed_unix_ms,
            } => {
                out[1] = STAGE_KIND_END;
                out[2] = NO_STAGE;
                write_u32(&mut out, 4, *sequence);
                write_u64(&mut out, 8, *session_id);
                write_u64(&mut out, 32, *observed_unix_ms);
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryRecord {
    Begin {
        sequence: u32,
        session_id: u64,
        count: u16,
        revision: u32,
        start_unix_ms: u64,
        end_unix_ms: u64,
    },
    Interval {
        sequence: u32,
        session_id: u64,
        index: u16,
        revision: u32,
        stage: SleepStage,
        start_unix_ms: u64,
        end_unix_ms: u64,
    },
    Commit {
        sequence: u32,
        session_id: u64,
        count: u16,
        revision: u32,
        start_unix_ms: u64,
        end_unix_ms: u64,
    },
}

impl SummaryRecord {
    pub fn parse(record: &[u8]) -> Result<Self, SleepError> {
        if record.len() != RECORD_SIZE {
            return Err(SleepError::InvalidRecordLength(record.len()));
        }
        let version = record[0];
        if version != RECORD_VERSION {
            return Err(SleepError::UnsupportedVersion(version));
        }
        let kind = record[1];
        let stage_code = record[2];
        let flags = record[3];
        let sequence = read_u32(record, 4);
        let session_id = read_u64(record, 8);
        let index_or_count = read_u16(record, 16);
        let reserved0 = read_u16(record, 18);
        let revision = read_u32(record, 20);
        let start_unix_ms = read_u64(record, 24);
        let end_unix_ms = read_u64(record, 32);
        if flags != 0 {
            return Err(SleepError::UnsupportedFlags {
                record: "final summary",
                flags,
            });
        }
        if reserved0 != 0 {
            return Err(SleepError::NonZeroReserved {
                record: "final summary",
                field: "reserved0",
            });
        }
        if session_id == 0 {
            return Err(SleepError::InvalidSessionId);
        }
        if revision == 0 {
            return Err(SleepError::InvalidRevision);
        }
        if !valid_utc_range(start_unix_ms, end_unix_ms) {
            return Err(SleepError::InvalidTimestamp);
        }
        match kind {
            FINAL_KIND_BEGIN => {
                if stage_code != NO_STAGE {
                    return Err(SleepError::InvalidStage(stage_code));
                }
                validate_final_count(index_or_count)?;
                Ok(Self::Begin {
                    sequence,
                    session_id,
                    count: index_or_count,
                    revision,
                    start_unix_ms,
                    end_unix_ms,
                })
            }
            FINAL_KIND_INTERVAL => {
                let stage = SleepStage::from_code(stage_code)
                    .ok_or(SleepError::InvalidStage(stage_code))?;
                if index_or_count >= MAX_FINAL_INTERVALS {
                    return Err(SleepError::InvalidIntervalIndex(index_or_count));
                }
                Ok(Self::Interval {
                    sequence,
                    session_id,
                    index: index_or_count,
                    revision,
                    stage,
                    start_unix_ms,
                    end_unix_ms,
                })
            }
            FINAL_KIND_COMMIT => {
                if stage_code != NO_STAGE {
                    return Err(SleepError::InvalidStage(stage_code));
                }
                validate_final_count(index_or_count)?;
                Ok(Self::Commit {
                    sequence,
                    session_id,
                    count: index_or_count,
                    revision,
                    start_unix_ms,
                    end_unix_ms,
                })
            }
            _ => Err(SleepError::InvalidKind {
                record: "final summary",
                kind,
            }),
        }
    }

    pub fn encode(&self) -> [u8; RECORD_SIZE] {
        let mut out = [0u8; RECORD_SIZE];
        out[0] = RECORD_VERSION;
        match self {
            Self::Begin {
                sequence,
                session_id,
                count,
                revision,
                start_unix_ms,
                end_unix_ms,
            } => {
                out[1] = FINAL_KIND_BEGIN;
                out[2] = NO_STAGE;
                write_u32(&mut out, 4, *sequence);
                write_u64(&mut out, 8, *session_id);
                write_u16(&mut out, 16, *count);
                write_u32(&mut out, 20, *revision);
                write_u64(&mut out, 24, *start_unix_ms);
                write_u64(&mut out, 32, *end_unix_ms);
            }
            Self::Interval {
                sequence,
                session_id,
                index,
                revision,
                stage,
                start_unix_ms,
                end_unix_ms,
            } => {
                out[1] = FINAL_KIND_INTERVAL;
                out[2] = stage.code();
                write_u32(&mut out, 4, *sequence);
                write_u64(&mut out, 8, *session_id);
                write_u16(&mut out, 16, *index);
                write_u32(&mut out, 20, *revision);
                write_u64(&mut out, 24, *start_unix_ms);
                write_u64(&mut out, 32, *end_unix_ms);
            }
            Self::Commit {
                sequence,
                session_id,
                count,
                revision,
                start_unix_ms,
                end_unix_ms,
            } => {
                out[1] = FINAL_KIND_COMMIT;
                out[2] = NO_STAGE;
                write_u32(&mut out, 4, *sequence);
                write_u64(&mut out, 8, *session_id);
                write_u16(&mut out, 16, *count);
                write_u32(&mut out, 20, *revision);
                write_u64(&mut out, 24, *start_unix_ms);
                write_u64(&mut out, 32, *end_unix_ms);
            }
        }
        out
    }
}

pub fn decode_stage_payload(payload: &[u8]) -> Result<Vec<StageRecord>, SleepError> {
    decode_records(payload, StageRecord::parse)
}

pub fn decode_summary_payload(payload: &[u8]) -> Result<Vec<SummaryRecord>, SleepError> {
    decode_records(payload, SummaryRecord::parse)
}

fn decode_records<T>(
    payload: &[u8],
    parse: fn(&[u8]) -> Result<T, SleepError>,
) -> Result<Vec<T>, SleepError> {
    if payload.is_empty() || payload.len() % RECORD_SIZE != 0 {
        return Err(SleepError::InvalidPayloadLength(payload.len()));
    }
    let mut records = Vec::with_capacity(payload.len() / RECORD_SIZE);
    for chunk in payload.chunks_exact(RECORD_SIZE) {
        records.push(parse(chunk)?);
    }
    Ok(records)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageObservation {
    pub slot_index: u16,
    pub stage: SleepStage,
    pub backfill: bool,
    pub first_observed_unix_ms: u64,
    pub observed_unix_ms: u64,
    pub revision_count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageTimelineSummary {
    pub session_id: Option<u64>,
    pub active: bool,
    pub slot_count: usize,
    pub revision_count: u64,
    pub latest_stage: Option<SleepStage>,
    pub latest_slot_start_unix_ms: Option<u64>,
    pub latest_observed_unix_ms: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct StageTimeline {
    session_id: Option<u64>,
    active: bool,
    slots: BTreeMap<u64, StageObservation>,
    revision_count: u64,
    last_observed_unix_ms: Option<u64>,
}

impl StageTimeline {
    pub fn apply(&mut self, record: &StageRecord) -> Result<(), SleepError> {
        match record {
            StageRecord::Stage {
                session_id,
                slot_index,
                slot_start_unix_ms,
                observed_unix_ms,
                stage,
                backfill,
                ..
            } => {
                if self.session_id != Some(*session_id) {
                    self.session_id = Some(*session_id);
                    self.active = true;
                    self.slots.clear();
                    self.revision_count = 0;
                } else if !self.active {
                    return Err(SleepError::StageAfterSessionEnd(*session_id));
                }
                if let Some(existing) = self.slots.get_mut(slot_start_unix_ms) {
                    if existing.stage == *stage {
                        if *observed_unix_ms >= existing.observed_unix_ms {
                            existing.slot_index = *slot_index;
                            existing.observed_unix_ms = *observed_unix_ms;
                            existing.backfill = existing.backfill && *backfill;
                        }
                    } else {
                        existing.slot_index = *slot_index;
                        existing.stage = *stage;
                        existing.backfill = *backfill;
                        existing.observed_unix_ms = *observed_unix_ms;
                        existing.revision_count = existing.revision_count.saturating_add(1);
                        self.revision_count = self.revision_count.saturating_add(1);
                    }
                } else {
                    self.slots.insert(
                        *slot_start_unix_ms,
                        StageObservation {
                            slot_index: *slot_index,
                            stage: *stage,
                            backfill: *backfill,
                            first_observed_unix_ms: *observed_unix_ms,
                            observed_unix_ms: *observed_unix_ms,
                            revision_count: 0,
                        },
                    );
                }
                self.last_observed_unix_ms = Some(
                    self.last_observed_unix_ms
                        .map_or(*observed_unix_ms, |previous| {
                            previous.max(*observed_unix_ms)
                        }),
                );
                Ok(())
            }
            StageRecord::SessionEnd {
                session_id,
                observed_unix_ms,
                ..
            } => {
                if self.session_id != Some(*session_id) {
                    return Err(SleepError::StageSessionMismatch {
                        expected: self.session_id,
                        actual: *session_id,
                    });
                }
                self.active = false;
                self.last_observed_unix_ms = Some(
                    self.last_observed_unix_ms
                        .map_or(*observed_unix_ms, |previous| {
                            previous.max(*observed_unix_ms)
                        }),
                );
                Ok(())
            }
        }
    }

    pub fn observations(&self) -> impl Iterator<Item = (u64, &StageObservation)> {
        self.slots
            .iter()
            .map(|(slot, observation)| (*slot, observation))
    }

    pub fn summary(&self) -> StageTimelineSummary {
        let (latest_slot, latest) = match self.slots.last_key_value() {
            Some((slot, observation)) => (Some(*slot), Some(observation.stage)),
            None => (None, None),
        };
        StageTimelineSummary {
            session_id: self.session_id,
            active: self.active,
            slot_count: self.slots.len(),
            revision_count: self.revision_count,
            latest_stage: latest,
            latest_slot_start_unix_ms: latest_slot,
            latest_observed_unix_ms: self.last_observed_unix_ms,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepInterval {
    pub stage: SleepStage,
    pub start_unix_ms: u64,
    pub end_unix_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepStats {
    pub total_span_ms: u64,
    pub recorded_duration_ms: u64,
    pub unrecorded_duration_ms: u64,
    pub awake_duration_ms: u64,
    pub sleep_span_ms: u64,
    pub sleep_duration_ms: u64,
    pub stage_durations_ms: [u64; 4],
    pub stage_percentages: [f64; 4],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalSleepSession {
    pub session_id: u64,
    pub revision: u32,
    pub start_unix_ms: u64,
    pub end_unix_ms: u64,
    pub intervals: Vec<SleepInterval>,
    pub stats: SleepStats,
}

#[derive(Clone, Debug, PartialEq)]
struct FinalCandidate {
    session_id: u64,
    revision: u32,
    count: u16,
    start_unix_ms: u64,
    end_unix_ms: u64,
    intervals: Vec<SleepInterval>,
}

#[derive(Clone, Debug, Default)]
pub struct FinalSleepAssembler {
    active: Option<FinalCandidate>,
    sessions: BTreeMap<u64, FinalSleepSession>,
    highest_seen_revision: BTreeMap<u64, u32>,
}

impl FinalSleepAssembler {
    pub fn apply(&mut self, record: &SummaryRecord) -> Result<bool, SleepError> {
        match record {
            SummaryRecord::Begin {
                session_id,
                count,
                revision,
                start_unix_ms,
                end_unix_ms,
                ..
            } => {
                self.active = None;
                let committed_revision = self
                    .sessions
                    .get(session_id)
                    .map(|session| session.revision);
                let highest_seen = self
                    .highest_seen_revision
                    .get(session_id)
                    .copied()
                    .into_iter()
                    .chain(committed_revision)
                    .max();
                if let Some(highest) = highest_seen {
                    if *revision < highest {
                        return Err(SleepError::StaleRevision {
                            session_id: *session_id,
                            revision: *revision,
                            committed: highest,
                        });
                    }
                }
                if let Some(committed) = self.sessions.get(session_id) {
                    if *revision == committed.revision
                        && (usize::from(*count) != committed.intervals.len()
                            || *start_unix_ms != committed.start_unix_ms
                            || *end_unix_ms != committed.end_unix_ms)
                    {
                        return Err(SleepError::RevisionConflict {
                            session_id: *session_id,
                            revision: *revision,
                        });
                    }
                }
                self.highest_seen_revision
                    .entry(*session_id)
                    .and_modify(|current| *current = (*current).max(*revision))
                    .or_insert(*revision);
                self.active = Some(FinalCandidate {
                    session_id: *session_id,
                    revision: *revision,
                    count: *count,
                    start_unix_ms: *start_unix_ms,
                    end_unix_ms: *end_unix_ms,
                    intervals: Vec::with_capacity(usize::from(*count)),
                });
                Ok(false)
            }
            SummaryRecord::Interval {
                session_id,
                index,
                revision,
                stage,
                start_unix_ms,
                end_unix_ms,
                ..
            } => {
                let error = if let Some(candidate) = self.active.as_mut() {
                    if candidate.session_id != *session_id || candidate.revision != *revision {
                        Some(SleepError::FinalSnapshotMismatch("session_id/revision"))
                    } else if usize::from(*index) != candidate.intervals.len() {
                        Some(SleepError::UnexpectedIntervalIndex {
                            expected: candidate.intervals.len(),
                            actual: *index,
                        })
                    } else if *start_unix_ms < candidate.start_unix_ms
                        || *end_unix_ms > candidate.end_unix_ms
                        || *start_unix_ms >= *end_unix_ms
                    {
                        Some(SleepError::InvalidIntervalRange)
                    } else if candidate
                        .intervals
                        .last()
                        .is_some_and(|previous| *start_unix_ms < previous.end_unix_ms)
                    {
                        Some(SleepError::NonMonotonicIntervals)
                    } else {
                        candidate.intervals.push(SleepInterval {
                            stage: *stage,
                            start_unix_ms: *start_unix_ms,
                            end_unix_ms: *end_unix_ms,
                        });
                        None
                    }
                } else {
                    Some(SleepError::NoActiveFinalSnapshot)
                };
                if let Some(error) = error {
                    self.active = None;
                    return Err(error);
                }
                Ok(false)
            }
            SummaryRecord::Commit {
                session_id,
                count,
                revision,
                start_unix_ms,
                end_unix_ms,
                ..
            } => {
                let Some(candidate) = self.active.take() else {
                    return Err(SleepError::NoActiveFinalSnapshot);
                };
                if candidate.session_id != *session_id {
                    return Err(SleepError::FinalSnapshotMismatch("session_id"));
                }
                if candidate.revision != *revision {
                    return Err(SleepError::FinalSnapshotMismatch("revision"));
                }
                if candidate.count != *count || candidate.intervals.len() != usize::from(*count) {
                    return Err(SleepError::FinalCountMismatch {
                        expected: candidate.count,
                        actual: candidate.intervals.len(),
                    });
                }
                if candidate.start_unix_ms != *start_unix_ms
                    || candidate.end_unix_ms != *end_unix_ms
                {
                    return Err(SleepError::FinalSnapshotMismatch("start/end"));
                }
                validate_intervals(&candidate)?;
                if let Some(committed) = self.sessions.get(&candidate.session_id) {
                    if candidate.revision < committed.revision {
                        return Err(SleepError::StaleRevision {
                            session_id: candidate.session_id,
                            revision: candidate.revision,
                            committed: committed.revision,
                        });
                    }
                    if candidate.revision == committed.revision {
                        if committed.start_unix_ms == candidate.start_unix_ms
                            && committed.end_unix_ms == candidate.end_unix_ms
                            && committed.intervals == candidate.intervals
                        {
                            return Ok(true);
                        }
                        return Err(SleepError::RevisionConflict {
                            session_id: candidate.session_id,
                            revision: candidate.revision,
                        });
                    }
                }
                let stats = calculate_stats(
                    candidate.start_unix_ms,
                    candidate.end_unix_ms,
                    &candidate.intervals,
                );
                self.sessions.insert(
                    candidate.session_id,
                    FinalSleepSession {
                        session_id: candidate.session_id,
                        revision: candidate.revision,
                        start_unix_ms: candidate.start_unix_ms,
                        end_unix_ms: candidate.end_unix_ms,
                        intervals: candidate.intervals,
                        stats,
                    },
                );
                Ok(true)
            }
        }
    }

    pub fn sessions(&self) -> Vec<FinalSleepSession> {
        let mut sessions: Vec<_> = self.sessions.values().cloned().collect();
        sessions.sort_by_key(|session| (session.start_unix_ms, session.session_id));
        sessions
    }

    pub fn session(&self, session_id: u64) -> Option<&FinalSleepSession> {
        self.sessions.get(&session_id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepSnapshot {
    pub stage: StageTimelineSummary,
    pub final_sessions: Vec<FinalSleepSession>,
    pub errors: u64,
    pub last_error: Option<String>,
}

fn validate_utc_ms(value: u64) -> bool {
    (UNIX_MIN_MS..=UNIX_MAX_MS).contains(&value)
}

fn valid_utc_range(start: u64, end: u64) -> bool {
    start < end && validate_utc_ms(start) && validate_utc_ms(end)
}

fn validate_final_count(count: u16) -> Result<(), SleepError> {
    if count == 0 || count > MAX_FINAL_INTERVALS {
        return Err(SleepError::InvalidCount(count));
    }
    Ok(())
}

fn validate_intervals(candidate: &FinalCandidate) -> Result<(), SleepError> {
    let mut previous_end = None;
    for interval in &candidate.intervals {
        if interval.start_unix_ms < candidate.start_unix_ms
            || interval.end_unix_ms > candidate.end_unix_ms
            || interval.start_unix_ms >= interval.end_unix_ms
        {
            return Err(SleepError::InvalidIntervalRange);
        }
        if let Some(previous) = previous_end {
            if interval.start_unix_ms < previous {
                return Err(SleepError::NonMonotonicIntervals);
            }
        }
        previous_end = Some(interval.end_unix_ms);
    }
    Ok(())
}

fn calculate_stats(
    start_unix_ms: u64,
    end_unix_ms: u64,
    intervals: &[SleepInterval],
) -> SleepStats {
    let mut durations = [0u64; 4];
    for interval in intervals {
        let duration = interval.end_unix_ms - interval.start_unix_ms;
        durations[usize::from(interval.stage.code())] += duration;
    }
    let total_span_ms = end_unix_ms - start_unix_ms;
    let recorded_duration_ms = durations.iter().copied().sum::<u64>();
    let unrecorded_duration_ms = total_span_ms.saturating_sub(recorded_duration_ms);
    let awake_duration_ms = durations[0];
    let sleep_span_ms = total_span_ms.saturating_sub(awake_duration_ms);
    let sleep_duration_ms = durations[1] + durations[2] + durations[3];
    let stage_percentages = [
        percentage(awake_duration_ms, total_span_ms),
        percentage(durations[1], sleep_span_ms),
        percentage(durations[2], sleep_span_ms),
        percentage(durations[3], sleep_span_ms),
    ];
    SleepStats {
        total_span_ms,
        recorded_duration_ms,
        unrecorded_duration_ms,
        awake_duration_ms,
        sleep_span_ms,
        sleep_duration_ms,
        stage_durations_ms: durations,
        stage_percentages,
    }
}

fn percentage(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        part as f64 / total as f64 * 100.0
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    let mut value = [0u8; 8];
    value.copy_from_slice(&bytes[offset..offset + 8]);
    u64::from_le_bytes(value)
}

fn write_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_700_000_000_000;
    const OBSERVED: u64 = 1_700_000_100_000;
    const SESSION: u64 = 0x1234_5678_9abc_def0;

    fn stage_record(index: u16, stage: SleepStage, backfill: bool) -> StageRecord {
        StageRecord::Stage {
            sequence: 1,
            session_id: SESSION,
            slot_index: index,
            slot_start_unix_ms: T0 + u64::from(index) * SLOT_DURATION_MS,
            observed_unix_ms: OBSERVED,
            stage,
            backfill,
        }
    }

    fn final_records(session_id: u64, revision: u32) -> Vec<SummaryRecord> {
        let start = T0;
        let end = start + 7_200_000;
        vec![
            SummaryRecord::Begin {
                sequence: 1,
                session_id,
                count: 4,
                revision,
                start_unix_ms: start,
                end_unix_ms: end,
            },
            SummaryRecord::Interval {
                sequence: 2,
                session_id,
                index: 0,
                revision,
                stage: SleepStage::Awake,
                start_unix_ms: start,
                end_unix_ms: start + 600_000,
            },
            SummaryRecord::Interval {
                sequence: 3,
                session_id,
                index: 1,
                revision,
                stage: SleepStage::Light,
                start_unix_ms: start + 600_000,
                end_unix_ms: start + 1_800_000,
            },
            SummaryRecord::Interval {
                sequence: 4,
                session_id,
                index: 2,
                revision,
                stage: SleepStage::Deep,
                start_unix_ms: start + 1_800_000,
                end_unix_ms: start + 4_200_000,
            },
            SummaryRecord::Interval {
                sequence: 5,
                session_id,
                index: 3,
                revision,
                stage: SleepStage::Rem,
                start_unix_ms: start + 4_200_000,
                end_unix_ms: end,
            },
            SummaryRecord::Commit {
                sequence: 6,
                session_id,
                count: 4,
                revision,
                start_unix_ms: start,
                end_unix_ms: end,
            },
        ]
    }

    #[test]
    fn stage_record_roundtrip_and_reserved_fields() {
        let record = stage_record(2, SleepStage::Deep, true);
        let encoded = record.encode();
        assert_eq!(StageRecord::parse(&encoded).unwrap(), record);

        let mut reserved = encoded;
        reserved[18] = 1;
        assert!(matches!(
            StageRecord::parse(&reserved),
            Err(SleepError::NonZeroReserved { .. })
        ));

        let mut bad_flags = encoded;
        bad_flags[3] = 0x02;
        assert!(matches!(
            StageRecord::parse(&bad_flags),
            Err(SleepError::UnsupportedFlags { .. })
        ));

        let end = StageRecord::SessionEnd {
            sequence: 9,
            session_id: SESSION,
            observed_unix_ms: OBSERVED,
        }
        .encode();
        assert!(matches!(
            StageRecord::parse(&end).unwrap(),
            StageRecord::SessionEnd { .. }
        ));
    }

    #[test]
    fn stage_timeline_overwrites_same_slot_without_inferring_gaps() {
        let mut timeline = StageTimeline::default();
        timeline
            .apply(&stage_record(0, SleepStage::Light, true))
            .unwrap();
        timeline
            .apply(&stage_record(0, SleepStage::Deep, false))
            .unwrap();
        timeline
            .apply(&stage_record(0, SleepStage::Deep, false))
            .unwrap();
        let slot_key = T0;
        let observations: Vec<_> = timeline.observations().collect();
        assert_eq!(observations.len(), 1);
        let (slot, observation) = observations[0];
        assert_eq!(slot, slot_key);
        assert_eq!(observation.stage, SleepStage::Deep);
        assert_eq!(observation.revision_count, 1);
        assert_eq!(observation.first_observed_unix_ms, OBSERVED);
        assert!(!observation.backfill);

        let summary = timeline.summary();
        assert!(summary.active);
        assert_eq!(summary.slot_count, 1);
        assert_eq!(summary.revision_count, 1);
        assert_eq!(summary.latest_stage, Some(SleepStage::Deep));

        timeline
            .apply(&StageRecord::SessionEnd {
                sequence: 3,
                session_id: SESSION,
                observed_unix_ms: OBSERVED + 1_000,
            })
            .unwrap();
        assert!(!timeline.summary().active);
        assert!(matches!(
            timeline.apply(&stage_record(1, SleepStage::Light, false)),
            Err(SleepError::StageAfterSessionEnd(_))
        ));

        let next_stage = StageRecord::Stage {
            sequence: 5,
            session_id: SESSION + 1,
            slot_index: 0,
            slot_start_unix_ms: T0 + SLOT_DURATION_MS,
            observed_unix_ms: OBSERVED + 3_000,
            stage: SleepStage::Rem,
            backfill: false,
        };
        timeline.apply(&next_stage).unwrap();
        let summary = timeline.summary();
        assert_eq!(summary.session_id, Some(SESSION + 1));
        assert_eq!(summary.slot_count, 1);
        assert_eq!(summary.revision_count, 0);
        assert_eq!(summary.latest_stage, Some(SleepStage::Rem));
    }

    #[test]
    fn final_snapshot_commits_only_after_complete_payload_and_computes_stats() {
        let records = final_records(0x99, 1);
        let mut payload = Vec::new();
        for record in &records[..3] {
            payload.extend_from_slice(&record.encode());
        }
        let first = decode_summary_payload(&payload).unwrap();
        assert_eq!(first.len(), 3);

        let mut rest = Vec::new();
        for record in &records[3..] {
            rest.extend_from_slice(&record.encode());
        }
        let second = decode_summary_payload(&rest).unwrap();

        let mut assembler = FinalSleepAssembler::default();
        for record in first.iter().chain(second.iter()) {
            assembler.apply(record).unwrap();
        }
        let sessions = assembler.sessions();
        assert_eq!(sessions.len(), 1);
        let session = &sessions[0];
        assert_eq!(session.session_id, 0x99);
        assert_eq!(session.revision, 1);
        assert_eq!(session.stats.total_span_ms, 7_200_000);
        assert_eq!(session.stats.recorded_duration_ms, 7_200_000);
        assert_eq!(session.stats.unrecorded_duration_ms, 0);
        assert_eq!(session.stats.awake_duration_ms, 600_000);
        assert_eq!(session.stats.sleep_span_ms, 6_600_000);
        assert_eq!(session.stats.sleep_duration_ms, 6_600_000);
        assert_eq!(
            session.stats.stage_durations_ms,
            [600_000, 1_200_000, 2_400_000, 3_000_000]
        );
        assert!((session.stats.stage_percentages[0] - 8.333_333_333_333_334).abs() < 1e-9);
        assert!((session.stats.stage_percentages[1] - 18.181_818_181_818_18).abs() < 1e-9);
        assert!((session.stats.stage_percentages[2] - 36.363_636_363_636_36).abs() < 1e-9);
        assert!((session.stats.stage_percentages[3] - 45.454_545_454_545_45).abs() < 1e-9);
    }

    #[test]
    fn final_snapshot_rejects_incomplete_duplicate_wrong_interval_and_stale_revision() {
        let records = final_records(0x99, 1);
        let mut assembler = FinalSleepAssembler::default();
        for record in &records {
            assembler.apply(record).unwrap();
        }

        for record in &records {
            assert!(assembler.apply(record).is_ok());
        }
        assert_eq!(assembler.sessions().len(), 1);
        assert_eq!(assembler.sessions()[0].revision, 1);

        let incomplete = final_records(0x99, 2);
        for record in &incomplete[..4] {
            assembler.apply(record).unwrap();
        }
        assert!(matches!(
            assembler.apply(&SummaryRecord::Commit {
                sequence: 12,
                session_id: 0x99,
                count: 4,
                revision: 2,
                start_unix_ms: T0,
                end_unix_ms: T0 + 7_200_000,
            }),
            Err(SleepError::FinalCountMismatch {
                expected: 4,
                actual: 3
            })
        ));
        assert_eq!(assembler.sessions()[0].revision, 1);

        let mut duplicate_index = Vec::new();
        duplicate_index.push(SummaryRecord::Begin {
            sequence: 20,
            session_id: 0x99,
            count: 2,
            revision: 3,
            start_unix_ms: T0,
            end_unix_ms: T0 + 600_000,
        });
        duplicate_index.push(SummaryRecord::Interval {
            sequence: 21,
            session_id: 0x99,
            index: 0,
            revision: 3,
            stage: SleepStage::Light,
            start_unix_ms: T0,
            end_unix_ms: T0 + 300_000,
        });
        duplicate_index.push(SummaryRecord::Interval {
            sequence: 22,
            session_id: 0x99,
            index: 0,
            revision: 3,
            stage: SleepStage::Deep,
            start_unix_ms: T0 + 300_000,
            end_unix_ms: T0 + 600_000,
        });
        assert!(assembler.apply(&duplicate_index[0]).unwrap() == false);
        assert!(assembler.apply(&duplicate_index[1]).unwrap() == false);
        assert!(matches!(
            assembler.apply(&duplicate_index[2]),
            Err(SleepError::UnexpectedIntervalIndex { .. })
        ));

        assert!(matches!(
            assembler.apply(&SummaryRecord::Begin {
                sequence: 30,
                session_id: 0x99,
                count: 4,
                revision: 1,
                start_unix_ms: T0,
                end_unix_ms: T0 + 7_200_000,
            }),
            Err(SleepError::StaleRevision { .. })
        ));
        assert_eq!(assembler.sessions()[0].revision, 1);
    }

    #[test]
    fn final_snapshot_rejects_overlapping_intervals() {
        let mut assembler = FinalSleepAssembler::default();
        assembler
            .apply(&SummaryRecord::Begin {
                sequence: 1,
                session_id: 0x77,
                count: 2,
                revision: 1,
                start_unix_ms: T0,
                end_unix_ms: T0 + 600_000,
            })
            .unwrap();
        assembler
            .apply(&SummaryRecord::Interval {
                sequence: 2,
                session_id: 0x77,
                index: 0,
                revision: 1,
                stage: SleepStage::Light,
                start_unix_ms: T0,
                end_unix_ms: T0 + 300_000,
            })
            .unwrap();
        assert!(matches!(
            assembler.apply(&SummaryRecord::Interval {
                sequence: 3,
                session_id: 0x77,
                index: 1,
                revision: 1,
                stage: SleepStage::Deep,
                start_unix_ms: T0 + 299_999,
                end_unix_ms: T0 + 600_000,
            }),
            Err(SleepError::NonMonotonicIntervals)
        ));
        assert!(assembler.sessions().is_empty());
    }

    #[test]
    fn payload_length_and_reserved_fields_are_strict() {
        assert!(matches!(
            decode_stage_payload(&[]),
            Err(SleepError::InvalidPayloadLength(0))
        ));
        assert!(matches!(
            decode_summary_payload(&[0u8; 41]),
            Err(SleepError::InvalidPayloadLength(41))
        ));
        let mut summary = SummaryRecord::Begin {
            sequence: 1,
            session_id: 1,
            count: 1,
            revision: 1,
            start_unix_ms: T0,
            end_unix_ms: T0 + 1_000,
        }
        .encode();
        summary[20] = 0;
        assert!(matches!(
            SummaryRecord::parse(&summary),
            Err(SleepError::InvalidRevision)
        ));
    }
}
