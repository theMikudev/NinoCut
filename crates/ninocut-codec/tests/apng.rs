use ninocut_codec::{decode_apng, encode_apng, Frame};

#[test]
fn apng_round_trip_returns_all_frames() {
    let first = Frame::new(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
    let second = Frame::new(2, 1, vec![0, 0, 255, 255, 255, 255, 0, 255]).unwrap();
    let bytes = encode_apng(&[first.clone(), second.clone()], 1, 30).unwrap();
    let decoded = decode_apng(&bytes).unwrap();
    assert_eq!(decoded, vec![first, second]);
}
