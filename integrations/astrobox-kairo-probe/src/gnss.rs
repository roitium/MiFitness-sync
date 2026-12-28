use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

const GNSS_FIX_PAYLOAD_SIZE: usize = 72;
const GNSS_SATELLITE_RECORD_SIZE: usize = 88;
const MAX_PLAUSIBLE_SATELLITES: u32 = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FixMode {
    #[default]
    None,
    Fix2d,
    Fix3d,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GnssFix {
    pub local_time_us: u64,
    pub utc_raw: u64,
    pub latitude: Option<f32>,
    pub longitude: Option<f32>,
    pub altitude_m: Option<f32>,
    pub altitude_ellipsoid_m: Option<f32>,
    pub eph_m: Option<f32>,
    pub epv_m: Option<f32>,
    pub hdop: Option<f32>,
    pub pdop: Option<f32>,
    pub vdop: Option<f32>,
    pub speed_mps: Option<f32>,
    pub course_deg: Option<f32>,
    pub satellites_used: u32,
    pub firmware_version: u32,
}

impl GnssFix {
    pub fn fix_mode(&self) -> FixMode {
        match (self.latitude, self.longitude, self.altitude_m) {
            (Some(_), Some(_), Some(_)) => FixMode::Fix3d,
            (Some(_), Some(_), None) => FixMode::Fix2d,
            _ => FixMode::None,
        }
    }

    pub fn hash_into<H: Hasher>(&self, state: &mut H) {
        self.local_time_us.hash(state);
        self.utc_raw.hash(state);
        hash_optional_f32(self.latitude, state);
        hash_optional_f32(self.longitude, state);
        hash_optional_f32(self.altitude_m, state);
        hash_optional_f32(self.altitude_ellipsoid_m, state);
        hash_optional_f32(self.eph_m, state);
        hash_optional_f32(self.epv_m, state);
        hash_optional_f32(self.hdop, state);
        hash_optional_f32(self.pdop, state);
        hash_optional_f32(self.vdop, state);
        hash_optional_f32(self.speed_mps, state);
        hash_optional_f32(self.course_deg, state);
        self.satellites_used.hash(state);
        self.firmware_version.hash(state);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GnssSatellites {
    pub gps: u32,
    pub glonass: u32,
    pub beidou: u32,
    pub galileo: u32,
    pub other: u32,
    pub total: u32,
}

pub fn parse_gnss0(payload: &[u8]) -> Option<GnssFix> {
    if payload.len() < GNSS_FIX_PAYLOAD_SIZE {
        return None;
    }

    let local_time_us = read_u64(payload, 0);
    let utc_raw = read_u64(payload, 8);
    if local_time_us == 0 && utc_raw == 0 {
        return None;
    }

    let latitude = finite_f32(payload, 16).filter(|value| (-90.0..=90.0).contains(value));
    let longitude = finite_f32(payload, 20).filter(|value| (-180.0..=180.0).contains(value));
    let altitude_m = finite_f32(payload, 24).filter(|value| (-1_000.0..=100_000.0).contains(value));
    let altitude_ellipsoid_m =
        finite_f32(payload, 28).filter(|value| (-1_000.0..=100_000.0).contains(value));

    let eph_m = positive_f32(payload, 32);
    let epv_m = positive_f32(payload, 36);
    let hdop = positive_f32(payload, 40);
    let pdop = positive_f32(payload, 44);
    let vdop = positive_f32(payload, 48);
    let speed_mps = finite_f32(payload, 52).filter(|value| (0.0..=500.0).contains(value));
    let course_deg = finite_f32(payload, 56).filter(|value| (0.0..=360.0).contains(value));
    let satellites_used = read_u32(payload, 60);
    let satellites_used = if satellites_used <= MAX_PLAUSIBLE_SATELLITES {
        satellites_used
    } else {
        0
    };

    Some(GnssFix {
        local_time_us,
        utc_raw,
        latitude,
        longitude,
        altitude_m,
        altitude_ellipsoid_m,
        eph_m,
        epv_m,
        hdop,
        pdop,
        vdop,
        speed_mps,
        course_deg,
        satellites_used,
        firmware_version: read_u32(payload, 64),
    })
}

pub fn parse_gnss_satellites(payload: &[u8]) -> Option<GnssSatellites> {
    let mut counts = GnssSatellites::default();
    let mut unknown: BTreeMap<u32, u32> = BTreeMap::new();
    let mut seen = false;

    for record in payload.chunks_exact(GNSS_SATELLITE_RECORD_SIZE) {
        let constellation = read_u32(record, 16);
        if constellation == 0 {
            continue;
        }
        let visible = read_u32(record, 12);
        if visible > MAX_PLAUSIBLE_SATELLITES {
            continue;
        }
        seen = true;
        match constellation {
            1 => counts.gps = counts.gps.max(visible),
            3 => counts.glonass = counts.glonass.max(visible),
            5 => counts.beidou = counts.beidou.max(visible),
            6 => counts.galileo = counts.galileo.max(visible),
            other => {
                unknown
                    .entry(other)
                    .and_modify(|value| *value = (*value).max(visible))
                    .or_insert(visible);
            }
        }
    }

    if !seen {
        return None;
    }
    counts.other = unknown.values().sum();
    counts.total = counts.gps + counts.glonass + counts.beidou + counts.galileo + counts.other;
    Some(counts)
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("u32 slice"))
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("u64 slice"))
}

fn finite_f32(bytes: &[u8], offset: usize) -> Option<f32> {
    let value = f32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("f32 slice"));
    value.is_finite().then_some(value)
}

fn positive_f32(bytes: &[u8], offset: usize) -> Option<f32> {
    finite_f32(bytes, offset).filter(|value| *value > 0.0 && *value < 1_000_000.0)
}

fn hash_optional_f32<H: Hasher>(value: Option<f32>, state: &mut H) {
    value.map(f32::to_bits).unwrap_or(u32::MAX).hash(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn put_f32(bytes: &mut [u8], offset: usize, value: f32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn parses_no_fix_payload_with_nan_coordinates() {
        let mut payload = vec![0u8; GNSS_FIX_PAYLOAD_SIZE];
        put_u64(&mut payload, 0, 832_505_000);
        put_u64(&mut payload, 8, 3_471_695_983);
        put_f32(&mut payload, 16, f32::NAN);
        put_f32(&mut payload, 20, f32::NAN);
        put_f32(&mut payload, 24, f32::NAN);
        put_f32(&mut payload, 28, f32::NAN);
        put_f32(&mut payload, 40, f32::NAN);

        let fix = parse_gnss0(&payload).expect("payload");
        assert_eq!(fix.fix_mode(), FixMode::None);
        assert_eq!(fix.latitude, None);
        assert_eq!(fix.longitude, None);
        assert_eq!(fix.satellites_used, 0);
    }

    #[test]
    fn parses_3d_fix_and_quality_fields() {
        let mut payload = vec![0u8; GNSS_FIX_PAYLOAD_SIZE];
        put_u64(&mut payload, 0, 832_505_000);
        put_u64(&mut payload, 8, 3_471_695_983);
        put_f32(&mut payload, 16, 34.2658);
        put_f32(&mut payload, 20, 108.9541);
        put_f32(&mut payload, 24, 403.5);
        put_f32(&mut payload, 28, 372.5);
        put_f32(&mut payload, 32, 4.2);
        put_f32(&mut payload, 36, 6.1);
        put_f32(&mut payload, 40, 1.1);
        put_f32(&mut payload, 44, 1.8);
        put_f32(&mut payload, 48, 1.4);
        put_f32(&mut payload, 52, 1.25);
        put_f32(&mut payload, 56, 83.5);
        put_u32(&mut payload, 60, 9);
        put_u32(&mut payload, 64, 2);

        let fix = parse_gnss0(&payload).expect("payload");
        assert_eq!(fix.fix_mode(), FixMode::Fix3d);
        assert_eq!(fix.latitude, Some(34.2658));
        assert_eq!(fix.longitude, Some(108.9541));
        assert_eq!(fix.altitude_m, Some(403.5));
        assert_eq!(fix.hdop, Some(1.1));
        assert_eq!(fix.pdop, Some(1.8));
        assert_eq!(fix.vdop, Some(1.4));
        assert_eq!(fix.satellites_used, 9);
        assert_eq!(fix.firmware_version, 2);
    }

    #[test]
    fn aggregates_satellites_by_constellation() {
        let mut payload = vec![0u8; GNSS_SATELLITE_RECORD_SIZE * 5];
        let rows = [(1u32, 4u32), (3, 2), (6, 3), (5, 7), (9, 1)];
        for (index, (constellation, visible)) in rows.iter().enumerate() {
            let offset = index * GNSS_SATELLITE_RECORD_SIZE;
            put_u64(&mut payload, offset, 100_000 + index as u64);
            put_u32(&mut payload, offset + 8, index as u32);
            put_u32(&mut payload, offset + 12, *visible);
            put_u32(&mut payload, offset + 16, *constellation);
            put_f32(&mut payload, offset + 20, 1_575_420_032.0);
        }

        let counts = parse_gnss_satellites(&payload).expect("payload");
        assert_eq!(counts.gps, 4);
        assert_eq!(counts.glonass, 2);
        assert_eq!(counts.beidou, 7);
        assert_eq!(counts.galileo, 3);
        assert_eq!(counts.other, 1);
        assert_eq!(counts.total, 17);
    }
}
