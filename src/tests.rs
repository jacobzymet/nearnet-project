use super::arrival_us;

#[test]
fn wire() {
    assert_eq!(arrival_us(0, 125, 1000, 100, true), Some(1000100));
    assert_eq!(arrival_us(0, 1, 0, 1, true), None);
    assert_eq!(arrival_us(0, 1, 100, 1, false), None);
}
