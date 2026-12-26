//! Integer-only geometry predicates for straight road segments.
//!
//! Coordinates are bounded to +/-16 km. All products and squared comparisons therefore fit in
//! i128 with ample headroom; no floating-point values participate in authoritative decisions.

use super::types::WorldPos;

/// Signed 2D orientation (cross product) of A->B and A->C in the x/z plane.
pub(super) fn orientation(a: WorldPos, b: WorldPos, c: WorldPos) -> i128 {
    let ab_x = i128::from(b.x) - i128::from(a.x);
    let ab_z = i128::from(b.z) - i128::from(a.z);
    let ac_x = i128::from(c.x) - i128::from(a.x);
    let ac_z = i128::from(c.z) - i128::from(a.z);
    ab_x * ac_z - ab_z * ac_x
}

/// Squared horizontal Euclidean distance.
pub(super) fn squared_distance(a: WorldPos, b: WorldPos) -> i128 {
    let dx = i128::from(a.x) - i128::from(b.x);
    let dz = i128::from(a.z) - i128::from(b.z);
    dx * dx + dz * dz
}

/// Returns true when P is on the closed segment A-B.
pub(super) fn point_on_segment(p: WorldPos, a: WorldPos, b: WorldPos) -> bool {
    orientation(a, b, p) == 0
        && (a.x.min(b.x)..=a.x.max(b.x)).contains(&p.x)
        && (a.z.min(b.z)..=a.z.max(b.z)).contains(&p.z)
}

/// Returns true when the two closed segments have any geometric point in common.
pub(super) fn segments_intersect(a: WorldPos, b: WorldPos, c: WorldPos, d: WorldPos) -> bool {
    let o1 = orientation(a, b, c);
    let o2 = orientation(a, b, d);
    let o3 = orientation(c, d, a);
    let o4 = orientation(c, d, b);

    if o1 == 0 && point_on_segment(c, a, b) {
        return true;
    }
    if o2 == 0 && point_on_segment(d, a, b) {
        return true;
    }
    if o3 == 0 && point_on_segment(a, c, d) {
        return true;
    }
    if o4 == 0 && point_on_segment(b, c, d) {
        return true;
    }

    opposite_signs(o1, o2) && opposite_signs(o3, o4)
}

/// Returns true when collinear segments overlap by a positive length.
pub(super) fn positive_collinear_overlap(
    a: WorldPos,
    b: WorldPos,
    c: WorldPos,
    d: WorldPos,
) -> bool {
    if orientation(a, b, c) != 0 || orientation(a, b, d) != 0 {
        return false;
    }

    let dx = (i128::from(b.x) - i128::from(a.x)).abs();
    let dz = (i128::from(b.z) - i128::from(a.z)).abs();
    let (a0, a1, c0, c1) = if dx >= dz {
        (
            i128::from(a.x.min(b.x)),
            i128::from(a.x.max(b.x)),
            i128::from(c.x.min(d.x)),
            i128::from(c.x.max(d.x)),
        )
    } else {
        (
            i128::from(a.z.min(b.z)),
            i128::from(a.z.max(b.z)),
            i128::from(c.z.min(d.z)),
            i128::from(c.z.max(d.z)),
        )
    };

    a0.max(c0) < a1.min(c1)
}

/// Returns true when P projects into the open interior of A-B and is within radius_mm
/// perpendicular distance of the segment body.
#[cfg(test)]
pub(super) fn projection_within_radius(
    p: WorldPos,
    a: WorldPos,
    b: WorldPos,
    radius_mm: i64,
) -> bool {
    let dx = i128::from(b.x) - i128::from(a.x);
    let dz = i128::from(b.z) - i128::from(a.z);
    let px = i128::from(p.x) - i128::from(a.x);
    let pz = i128::from(p.z) - i128::from(a.z);
    let length_squared = dx * dx + dz * dz;
    if length_squared == 0 {
        return false;
    }

    let dot = px * dx + pz * dz;
    if dot <= 0 || dot >= length_squared {
        return false;
    }

    let cross = dx * pz - dz * px;
    let radius = i128::from(radius_mm);
    cross * cross <= radius * radius * length_squared
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RationalPoint {
    pub x_numerator: i128,
    pub z_numerator: i128,
    pub denominator: i128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SegmentIntersection {
    pub point: RationalPoint,
    pub first_parameter_numerator: i128,
    pub first_parameter_denominator: i128,
    pub second_parameter_numerator: i128,
    pub second_parameter_denominator: i128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SegmentProjection {
    pub point: RationalPoint,
    pub parameter_numerator: i128,
    pub parameter_denominator: i128,
    pub distance_numerator: i128,
    pub distance_denominator: i128,
}

/// Returns the exact non-parallel intersection when both closed-segment parameters are in [0, 1].
pub(super) fn segment_intersection(
    a: WorldPos,
    b: WorldPos,
    c: WorldPos,
    d: WorldPos,
) -> Option<SegmentIntersection> {
    let first_dx = i128::from(b.x) - i128::from(a.x);
    let first_dz = i128::from(b.z) - i128::from(a.z);
    let second_dx = i128::from(d.x) - i128::from(c.x);
    let second_dz = i128::from(d.z) - i128::from(c.z);
    let offset_x = i128::from(c.x) - i128::from(a.x);
    let offset_z = i128::from(c.z) - i128::from(a.z);

    let mut denominator = first_dx * second_dz - first_dz * second_dx;
    if denominator == 0 {
        return None;
    }

    let mut first_numerator = offset_x * second_dz - offset_z * second_dx;
    let mut second_numerator = offset_x * first_dz - offset_z * first_dx;
    if denominator < 0 {
        denominator = -denominator;
        first_numerator = -first_numerator;
        second_numerator = -second_numerator;
    }

    if first_numerator < 0
        || first_numerator > denominator
        || second_numerator < 0
        || second_numerator > denominator
    {
        return None;
    }

    Some(SegmentIntersection {
        point: RationalPoint {
            x_numerator: i128::from(a.x) * denominator + first_numerator * first_dx,
            z_numerator: i128::from(a.z) * denominator + first_numerator * first_dz,
            denominator,
        },
        first_parameter_numerator: first_numerator,
        first_parameter_denominator: denominator,
        second_parameter_numerator: second_numerator,
        second_parameter_denominator: denominator,
    })
}

/// Returns the exact orthogonal projection when it lies in the open finite-segment interior.
pub(super) fn orthogonal_projection(
    point: WorldPos,
    start: WorldPos,
    end: WorldPos,
) -> Option<SegmentProjection> {
    let dx = i128::from(end.x) - i128::from(start.x);
    let dz = i128::from(end.z) - i128::from(start.z);
    let px = i128::from(point.x) - i128::from(start.x);
    let pz = i128::from(point.z) - i128::from(start.z);
    let length_squared = dx * dx + dz * dz;
    if length_squared == 0 {
        return None;
    }

    let dot = px * dx + pz * dz;
    if dot <= 0 || dot >= length_squared {
        return None;
    }

    let cross = dx * pz - dz * px;
    Some(SegmentProjection {
        point: RationalPoint {
            x_numerator: i128::from(start.x) * length_squared + dot * dx,
            z_numerator: i128::from(start.z) * length_squared + dot * dz,
            denominator: length_squared,
        },
        parameter_numerator: dot,
        parameter_denominator: length_squared,
        distance_numerator: cross * cross,
        distance_denominator: length_squared,
    })
}

/// Compares non-negative rational values without cross-multiplication overflow.
pub(super) fn compare_nonnegative_rationals(
    mut left_numerator: i128,
    mut left_denominator: i128,
    mut right_numerator: i128,
    mut right_denominator: i128,
) -> std::cmp::Ordering {
    debug_assert!(left_numerator >= 0 && right_numerator >= 0);
    debug_assert!(left_denominator > 0 && right_denominator > 0);

    let mut reversed = false;
    loop {
        let left_quotient = left_numerator / left_denominator;
        let right_quotient = right_numerator / right_denominator;
        if left_quotient != right_quotient {
            let ordering = left_quotient.cmp(&right_quotient);
            return if reversed {
                ordering.reverse()
            } else {
                ordering
            };
        }

        left_numerator %= left_denominator;
        right_numerator %= right_denominator;
        if left_numerator == 0 || right_numerator == 0 {
            let ordering = match (left_numerator == 0, right_numerator == 0) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                (false, false) => unreachable!(),
            };
            return if reversed {
                ordering.reverse()
            } else {
                ordering
            };
        }

        std::mem::swap(&mut left_numerator, &mut left_denominator);
        std::mem::swap(&mut right_numerator, &mut right_denominator);
        reversed = !reversed;
    }
}

/// Rounds an exact rational millimetre coordinate to the nearest integer, ties away from zero.
pub(super) fn round_half_away_from_zero(numerator: i128, denominator: i128) -> Option<i64> {
    if denominator <= 0 {
        return None;
    }

    let mut quotient = numerator / denominator;
    let remainder = numerator % denominator;
    if remainder.abs() * 2 >= denominator {
        quotient = if numerator < 0 {
            quotient.checked_sub(1)?
        } else {
            quotient.checked_add(1)?
        };
    }

    i64::try_from(quotient).ok()
}

/// Quantizes a rational intersection or projection to integer millimetres.
pub(super) fn quantize_rational_point(point: RationalPoint) -> Option<WorldPos> {
    Some(WorldPos::new(
        round_half_away_from_zero(point.x_numerator, point.denominator)?,
        0,
        round_half_away_from_zero(point.z_numerator, point.denominator)?,
    ))
}

fn opposite_signs(a: i128, b: i128) -> bool {
    (a < 0 && b > 0) || (a > 0 && b < 0)
}

/// Returns true when P is at most radius_mm from the finite segment A-B.
///
/// Unlike the endpoint snap projection test, this includes both finite endpoint regions.
pub(super) fn point_within_segment_radius(
    p: WorldPos,
    a: WorldPos,
    b: WorldPos,
    radius_mm: i64,
) -> bool {
    let dx = i128::from(b.x) - i128::from(a.x);
    let dz = i128::from(b.z) - i128::from(a.z);
    let px = i128::from(p.x) - i128::from(a.x);
    let pz = i128::from(p.z) - i128::from(a.z);
    let length_squared = dx * dx + dz * dz;
    let radius_squared = i128::from(radius_mm).pow(2);

    if length_squared == 0 {
        return px * px + pz * pz <= radius_squared;
    }

    let dot = px * dx + pz * dz;
    if dot <= 0 {
        return squared_distance(p, a) <= radius_squared;
    }
    if dot >= length_squared {
        return squared_distance(p, b) <= radius_squared;
    }

    let cross = dx * pz - dz * px;
    cross * cross <= radius_squared * length_squared
}

/// Returns true when the segment A-B bounding box, expanded by padding_mm, intersects C-D.
pub(super) fn expanded_bounds_intersect(
    a: WorldPos,
    b: WorldPos,
    c: WorldPos,
    d: WorldPos,
    padding_mm: i64,
) -> bool {
    let padding = i128::from(padding_mm);
    let min_ax = i128::from(a.x.min(b.x)) - padding;
    let max_ax = i128::from(a.x.max(b.x)) + padding;
    let min_az = i128::from(a.z.min(b.z)) - padding;
    let max_az = i128::from(a.z.max(b.z)) + padding;

    let min_cx = i128::from(c.x.min(d.x));
    let max_cx = i128::from(c.x.max(d.x));
    let min_cz = i128::from(c.z.min(d.z));
    let max_cz = i128::from(c.z.max(d.z));

    min_ax <= max_cx && min_cx <= max_ax && min_az <= max_cz && min_cz <= max_az
}

#[cfg(test)]
mod tests {
    use super::{
        RationalPoint, compare_nonnegative_rationals, expanded_bounds_intersect,
        orthogonal_projection, point_on_segment, point_within_segment_radius,
        positive_collinear_overlap, projection_within_radius, quantize_rational_point,
        round_half_away_from_zero, segment_intersection, segments_intersect, squared_distance,
    };
    use crate::road::types::WorldPos;
    use std::cmp::Ordering;

    fn p(x: i64, z: i64) -> WorldPos {
        WorldPos::new(x, 0, z)
    }

    #[test]
    fn integer_geometry_predicates_cover_intersection_and_overlap() {
        assert_eq!(squared_distance(p(0, 0), p(3, 4)), 25);
        assert!(point_on_segment(p(5, 0), p(0, 0), p(10, 0)));
        assert!(segments_intersect(p(0, 0), p(10, 10), p(0, 10), p(10, 0)));
        assert!(segments_intersect(p(0, 0), p(10, 0), p(10, 0), p(20, 0)));
        assert!(positive_collinear_overlap(
            p(0, 0),
            p(10, 0),
            p(5, 0),
            p(15, 0)
        ));
        assert!(!positive_collinear_overlap(
            p(0, 0),
            p(10, 0),
            p(10, 0),
            p(20, 0)
        ));
        assert!(!segments_intersect(p(0, 0), p(10, 0), p(0, 1), p(10, 1)));
    }

    #[test]
    fn body_projection_uses_a_closed_four_metre_radius() {
        assert!(projection_within_radius(
            p(5_000, 4_000),
            p(0, 0),
            p(10_000, 0),
            4_000
        ));
        assert!(!projection_within_radius(
            p(5_000, 4_001),
            p(0, 0),
            p(10_000, 0),
            4_000
        ));
        assert!(!projection_within_radius(
            p(0, 1),
            p(0, 0),
            p(10_000, 0),
            4_000
        ));
        assert!(!projection_within_radius(
            p(10_000, 1),
            p(0, 0),
            p(10_000, 0),
            4_000
        ));
    }

    #[test]
    fn half_millimetre_rounding_is_away_from_zero() {
        assert_eq!(round_half_away_from_zero(1, 2), Some(1));
        assert_eq!(round_half_away_from_zero(-1, 2), Some(-1));
        assert_eq!(round_half_away_from_zero(3, 2), Some(2));
        assert_eq!(round_half_away_from_zero(-3, 2), Some(-2));
        assert_eq!(
            quantize_rational_point(RationalPoint {
                x_numerator: -1,
                z_numerator: 1,
                denominator: 2,
            }),
            Some(p(-1, 1))
        );
    }

    #[test]
    fn rational_intersection_quantization_is_direction_independent() {
        let forward = segment_intersection(p(0, 0), p(2, 1), p(0, 1), p(2, 0)).unwrap();
        let reversed = segment_intersection(p(2, 1), p(0, 0), p(2, 0), p(0, 1)).unwrap();
        assert_eq!(quantize_rational_point(forward.point), Some(p(1, 1)));
        assert_eq!(quantize_rational_point(reversed.point), Some(p(1, 1)));

        let negative = segment_intersection(p(0, 0), p(2, -1), p(0, -1), p(2, 0)).unwrap();
        assert_eq!(quantize_rational_point(negative.point), Some(p(1, -1)));
    }

    #[test]
    fn rational_projection_is_direction_independent() {
        let forward = orthogonal_projection(p(10_000, 4_000), p(0, 0), p(20_000, 1)).unwrap();
        let reversed = orthogonal_projection(p(10_000, 4_000), p(20_000, 1), p(0, 0)).unwrap();
        assert_eq!(
            quantize_rational_point(forward.point),
            quantize_rational_point(reversed.point)
        );
    }

    #[test]
    fn rational_comparison_does_not_require_cross_multiplication() {
        assert_eq!(compare_nonnegative_rationals(1, 2, 2, 3), Ordering::Less);
        assert_eq!(compare_nonnegative_rationals(7, 14, 1, 2), Ordering::Equal);
        assert_eq!(compare_nonnegative_rationals(3, 4, 2, 3), Ordering::Greater);
    }

    #[test]
    fn finite_segment_distance_includes_both_endpoint_regions() {
        assert!(point_within_segment_radius(
            p(0, 4_000),
            p(0, 0),
            p(20_000, 0),
            4_000
        ));
        assert!(!point_within_segment_radius(
            p(0, 4_001),
            p(0, 0),
            p(20_000, 0),
            4_000
        ));
        assert!(point_within_segment_radius(
            p(10_000, 4_000),
            p(0, 0),
            p(20_000, 0),
            4_000
        ));
    }

    #[test]
    fn candidate_bounds_include_the_requested_padding() {
        assert!(expanded_bounds_intersect(
            p(0, 0),
            p(10_000, 0),
            p(5_000, 4_000),
            p(5_000, 5_000),
            4_000
        ));
        assert!(!expanded_bounds_intersect(
            p(0, 0),
            p(10_000, 0),
            p(5_000, 4_001),
            p(5_000, 5_000),
            4_000
        ));
    }
}
