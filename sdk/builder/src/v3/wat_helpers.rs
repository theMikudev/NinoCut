//! Self-contained WAT runtime helpers for v3 effect modules (no imports).

/// Core helpers shared by every v3 module.
pub const CORE_WAT: &str = r###"
  (func $fail (param $status i32)
    (i32.store (i32.const 0) (local.get $status))
    (i32.store offset=4 (i32.const 0) (i32.const 0))
    (i32.store offset=8 (i32.const 0) (i32.const 0))
    (i32.store offset=12 (i32.const 0) (i32.const 0))
    (i32.store offset=16 (i32.const 0) (i32.const 0))
    (i32.store offset=20 (i32.const 0) (i32.const 0))
    (i32.store offset=24 (i32.const 0) (i32.const 0))
    (i32.store offset=28 (i32.const 0) (i32.const 0))
    (i32.store offset=32 (i32.const 0) (i32.const 0))
    (i32.store offset=36 (i32.const 0) (i32.const 0)))
  (func $to_byte (param $v f32) (result i32)
    (i32.trunc_sat_f32_s
      (f32.add
        (f32.mul
          (f32.min (f32.max (local.get $v) (f32.const 0)) (f32.const 1))
          (f32.const 255))
        (f32.const 0.5))))
  (func $store_rgba8
    (param $ptr i32) (param $r f32) (param $g f32) (param $b f32) (param $a f32)
    (i32.store8 (local.get $ptr) (call $to_byte (local.get $r)))
    (i32.store8 (i32.add (local.get $ptr) (i32.const 1)) (call $to_byte (local.get $g)))
    (i32.store8 (i32.add (local.get $ptr) (i32.const 2)) (call $to_byte (local.get $b)))
    (i32.store8 (i32.add (local.get $ptr) (i32.const 3)) (call $to_byte (local.get $a))))
  (func $round_out (param $x f32) (result f32)
    (f32.copysign
      (f32.floor (f32.add (f32.abs (local.get $x)) (f32.const 0.5)))
      (local.get $x)))
  (func $rem (param $a f32) (param $b f32) (result f32)
    (if (f32.ne (local.get $a) (local.get $a)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $b) (local.get $b)) (then (return (f32.const 0))))
    (if (f32.eq (local.get $b) (f32.const 0)) (then (return (f32.const 0))))
    (f32.sub
      (local.get $a)
      (f32.mul (f32.trunc (f32.div (local.get $a) (local.get $b))) (local.get $b))))
  (func $m_clamp (param $x f32) (param $lo f32) (param $hi f32) (result f32)
    (f32.min (f32.max (local.get $x) (local.get $lo)) (local.get $hi)))
  (func $m_mix (param $a f32) (param $b f32) (param $t f32) (result f32)
    (f32.add (local.get $a) (f32.mul (f32.sub (local.get $b) (local.get $a)) (local.get $t))))
  (func $m_fract (param $x f32) (result f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (f32.sub (local.get $x) (f32.floor (local.get $x))))
  (func $m_sign (param $x f32) (result f32)
    (if (result f32) (f32.gt (local.get $x) (f32.const 0))
      (then (f32.const 1))
      (else (if (result f32) (f32.lt (local.get $x) (f32.const 0))
        (then (f32.const -1))
        (else (f32.const 0))))))
  (func $m_sqrt (param $x f32) (result f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.lt (local.get $x) (f32.const 0)) (then (return (f32.const 0))))
    (f32.sqrt (local.get $x)))
  (func $m_step (param $edge f32) (param $x f32) (result f32)
    (if (result f32) (f32.lt (local.get $x) (local.get $edge))
      (then (f32.const 0))
      (else (f32.const 1))))
  (func $m_mod (param $a f32) (param $b f32) (result f32)
    (if (f32.ne (local.get $a) (local.get $a)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $b) (local.get $b)) (then (return (f32.const 0))))
    (if (f32.eq (local.get $b) (f32.const 0)) (then (return (f32.const 0))))
    (f32.sub
      (local.get $a)
      (f32.mul (f32.floor (f32.div (local.get $a) (local.get $b))) (local.get $b))))
  (func $m_smoothstep (param $e0 f32) (param $e1 f32) (param $x f32) (result f32)
    (local $t f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.eq (local.get $e0) (local.get $e1))
      (then
        (return (if (result f32) (f32.lt (local.get $x) (local.get $e0))
          (then (f32.const 0))
          (else (f32.const 1))))))
    (local.set $t
      (f32.div
        (f32.sub (local.get $x) (local.get $e0))
        (f32.sub (local.get $e1) (local.get $e0))))
    (local.set $t (f32.min (f32.max (local.get $t) (f32.const 0)) (f32.const 1)))
    (f32.mul
      (f32.mul (local.get $t) (local.get $t))
      (f32.sub (f32.const 3) (f32.mul (f32.const 2) (local.get $t)))))
"###;

/// Math built-in helper functions.
pub const MATH_WAT: &str = r###"
  (func $m_sin (param $x f32) (result f32)
    (local $r f32)
    (local $r2 f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (local.set $r
      (f32.sub
        (local.get $x)
        (f32.mul
          (f32.nearest (f32.div (local.get $x) (f32.const 6.283185307179586)))
          (f32.const 6.283185307179586))))
    (if (f32.gt (local.get $r) (f32.const 1.5707963267948966))
      (then (local.set $r (f32.sub (f32.const 3.141592653589793) (local.get $r)))))
    (if (f32.lt (local.get $r) (f32.const -1.5707963267948966))
      (then (local.set $r (f32.sub (f32.const -3.141592653589793) (local.get $r)))))
    (local.set $r2 (f32.mul (local.get $r) (local.get $r)))
    (f32.mul
      (local.get $r)
      (f32.add
        (f32.const 1)
        (f32.mul
          (local.get $r2)
          (f32.add
            (f32.const -0.16666666666666666)
            (f32.mul
              (local.get $r2)
              (f32.add
                (f32.const 0.008333333333333333)
                (f32.mul
                  (local.get $r2)
                  (f32.add
                    (f32.const -0.0001984126984126984)
                    (f32.mul
                      (local.get $r2)
                      (f32.add
                        (f32.const 0.0000027557319223985893)
                        (f32.mul
                          (local.get $r2)
                          (f32.const -0.00000002505210838544172)))))))))))))
  (func $m_cos (param $x f32) (result f32)
    (call $m_sin (f32.add (local.get $x) (f32.const 1.5707963267948966))))
  (func $m_tan (param $x f32) (result f32)
    (local $s f32)
    (local $c f32)
    (local.set $s (call $m_sin (local.get $x)))
    (local.set $c (call $m_cos (local.get $x)))
    (if (f32.lt (f32.abs (local.get $c)) (f32.const 0.000001))
      (then (return (f32.copysign (f32.const 1e30) (local.get $s)))))
    (f32.div (local.get $s) (local.get $c)))
  (func $m_atan (param $x f32) (result f32)
    (local $a f32)
    (local $a2 f32)
    (local $neg i32)
    (local $comp i32)
    (local $quad i32)
    (local $p f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (local.set $neg (f32.lt (local.get $x) (f32.const 0)))
    (local.set $a (f32.abs (local.get $x)))
    (if (f32.gt (local.get $a) (f32.const 1))
      (then
        (local.set $comp (i32.const 1))
        (local.set $a (f32.div (f32.const 1) (local.get $a)))))
    (if (f32.gt (local.get $a) (f32.const 0.41421356237309503))
      (then
        (local.set $quad (i32.const 1))
        (local.set $a
          (f32.div
            (f32.sub (local.get $a) (f32.const 1))
            (f32.add (local.get $a) (f32.const 1))))))
    (local.set $a2 (f32.mul (local.get $a) (local.get $a)))
    (local.set $p
      (f32.mul
        (local.get $a)
        (f32.add
          (f32.const 1)
          (f32.mul
            (local.get $a2)
            (f32.add
              (f32.const -0.3333333333333333)
              (f32.mul
                (local.get $a2)
                (f32.add
                  (f32.const 0.2)
                  (f32.mul
                    (local.get $a2)
                    (f32.add
                      (f32.const -0.14285714285714285)
                      (f32.mul
                        (local.get $a2)
                        (f32.add
                          (f32.const 0.1111111111111111)
                          (f32.mul
                            (local.get $a2)
                            (f32.add
                              (f32.const -0.09090909090909091)
                              (f32.mul
                                (local.get $a2)
                                (f32.const 0.07692307692307693)))))))))))))))
    (if (local.get $quad)
      (then (local.set $p (f32.add (local.get $p) (f32.const 0.7853981633974483)))))
    (if (local.get $comp)
      (then (local.set $p (f32.sub (f32.const 1.5707963267948966) (local.get $p)))))
    (if (local.get $neg) (then (local.set $p (f32.neg (local.get $p)))))
    (local.get $p))
  (func $m_atan2 (param $y f32) (param $x f32) (result f32)
    (if (f32.ne (local.get $y) (local.get $y)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.gt (local.get $x) (f32.const 0))
      (then (return (call $m_atan (f32.div (local.get $y) (local.get $x))))))
    (if (f32.lt (local.get $x) (f32.const 0))
      (then
        (if (f32.ge (local.get $y) (f32.const 0))
          (then (return (f32.add (call $m_atan (f32.div (local.get $y) (local.get $x))) (f32.const 3.141592653589793))))
          (else (return (f32.sub (call $m_atan (f32.div (local.get $y) (local.get $x))) (f32.const 3.141592653589793)))))))
    (if (f32.gt (local.get $y) (f32.const 0))
      (then (return (f32.const 1.5707963267948966))))
    (if (f32.lt (local.get $y) (f32.const 0))
      (then (return (f32.const -1.5707963267948966))))
    (f32.const 0))
  (func $m_asin (param $x f32) (result f32)
    (local $v f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (local.set $v (f32.min (f32.max (local.get $x) (f32.const -1)) (f32.const 1)))
    (if (f32.ge (f32.abs (local.get $v)) (f32.const 1))
      (then (return (f32.copysign (f32.const 1.5707963267948966) (local.get $v)))))
    (call $m_atan
      (f32.div
        (local.get $v)
        (f32.sqrt (f32.sub (f32.const 1) (f32.mul (local.get $v) (local.get $v)))))))
  (func $m_acos (param $x f32) (result f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (f32.sub
      (f32.const 1.5707963267948966)
      (call $m_asin (local.get $x))))
  (func $m_exp (param $x f32) (result f32)
    (local $k i32)
    (local $r f32)
    (local $p f32)
    (local $scale f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.gt (local.get $x) (f32.const 88))
      (then (return (f32.const 1e30))))
    (if (f32.lt (local.get $x) (f32.const -87))
      (then (return (f32.const 0))))
    (local.set $k
      (i32.trunc_sat_f32_s
        (f32.floor
          (f32.add (f32.mul (local.get $x) (f32.const 1.4426950408889634)) (f32.const 0.5)))))
    (local.set $r
      (f32.sub
        (local.get $x)
        (f32.mul (f32.convert_i32_s (local.get $k)) (f32.const 0.6931471805599453))))
    (local.set $p
      (f32.add
        (f32.const 1)
        (f32.mul
          (local.get $r)
          (f32.add
            (f32.const 1)
            (f32.mul
              (local.get $r)
              (f32.add
                (f32.const 0.5)
                (f32.mul
                  (local.get $r)
                  (f32.add
                    (f32.const 0.16666666666666666)
                    (f32.mul
                      (local.get $r)
                      (f32.add
                        (f32.const 0.041666666666666664)
                        (f32.mul
                          (local.get $r)
                          (f32.add
                            (f32.const 0.008333333333333333)
                            (f32.mul (local.get $r) (f32.const 0.001388888888888889))))))))))))))
    (if (i32.lt_s (local.get $k) (i32.const -126))
      (then (return (f32.const 0))))
    (if (i32.gt_s (local.get $k) (i32.const 127))
      (then (return (f32.const 1e30))))
    (local.set $scale
      (f32.reinterpret_i32
        (i32.shl (i32.add (local.get $k) (i32.const 127)) (i32.const 23))))
    (f32.mul (local.get $p) (local.get $scale)))
  (func $m_exp2 (param $x f32) (result f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (call $m_exp (f32.mul (local.get $x) (f32.const 0.6931471805599453))))
  (func $m_log (param $x f32) (result f32)
    (local $v f32)
    (local $bits i32)
    (local $e i32)
    (local $m f32)
    (local $y f32)
    (local $y2 f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const -1e30))))
    (if (f32.le (local.get $x) (f32.const 0)) (then (return (f32.const -1e30))))
    (local.set $v (local.get $x))
    (local.set $e (i32.const 0))
    (if (f32.lt (local.get $v) (f32.const 0.000000000000000000000000000001))
      (then
        (local.set $v (f32.mul (local.get $v) (f32.const 16777216)))
        (local.set $e (i32.const -24))))
    (local.set $bits (i32.reinterpret_f32 (local.get $v)))
    (local.set $e
      (i32.add
        (local.get $e)
        (i32.sub
          (i32.and (i32.shr_u (local.get $bits) (i32.const 23)) (i32.const 255))
          (i32.const 127))))
    (local.set $m
      (f32.reinterpret_i32
        (i32.or
          (i32.and (local.get $bits) (i32.const 8388607))
          (i32.const 1065353216))))
    (local.set $y
      (f32.div (f32.sub (local.get $m) (f32.const 1)) (f32.add (local.get $m) (f32.const 1))))
    (local.set $y2 (f32.mul (local.get $y) (local.get $y)))
    (f32.add
      (f32.mul (f32.convert_i32_s (local.get $e)) (f32.const 0.6931471805599453))
      (f32.mul
        (f32.mul (f32.const 2) (local.get $y))
        (f32.add
          (f32.const 1)
          (f32.mul
            (local.get $y2)
            (f32.add
              (f32.const 0.3333333333333333)
              (f32.mul
                (local.get $y2)
                (f32.add
                  (f32.const 0.2)
                  (f32.mul
                    (local.get $y2)
                    (f32.add
                      (f32.const 0.14285714285714285)
                      (f32.mul
                        (local.get $y2)
                        (f32.add
                          (f32.const 0.1111111111111111)
                          (f32.mul
                            (local.get $y2)
                            (f32.add
                              (f32.const 0.09090909090909091)
                              (f32.mul (local.get $y2) (f32.const 0.07692307692307693))))))))))))))))
  (func $m_log2 (param $x f32) (result f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const -1e30))))
    (if (f32.le (local.get $x) (f32.const 0)) (then (return (f32.const -1e30))))
    (f32.mul (call $m_log (local.get $x)) (f32.const 1.4426950408889634)))
  (func $m_log10 (param $x f32) (result f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const -1e30))))
    (if (f32.le (local.get $x) (f32.const 0)) (then (return (f32.const -1e30))))
    (f32.mul (call $m_log (local.get $x)) (f32.const 0.4342944819032518)))
  (func $m_pow (param $a f32) (param $b f32) (result f32)
    (local $mag f32)
    (local $neg i32)
    (local $bi f32)
    (local $half f32)
    (if (f32.ne (local.get $a) (local.get $a)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $b) (local.get $b)) (then (return (f32.const 0))))
    (if (f32.eq (local.get $b) (f32.const 0)) (then (return (f32.const 1))))
    (if (f32.eq (local.get $a) (f32.const 0))
      (then
        (if (f32.gt (local.get $b) (f32.const 0))
          (then (return (f32.const 0)))
          (else (return (f32.const 1e30))))))
    (if (f32.lt (local.get $a) (f32.const 0))
      (then
        (local.set $bi (f32.trunc (local.get $b)))
        (if (f32.ne (local.get $bi) (local.get $b))
          (then (return (f32.const 0))))
        (local.set $half (f32.trunc (f32.mul (local.get $bi) (f32.const 0.5))))
        (local.set $neg
          (f32.ne (f32.sub (local.get $bi) (f32.mul (local.get $half) (f32.const 2))) (f32.const 0)))
        (local.set $a (f32.neg (local.get $a)))))
    (if (f32.gt (local.get $a) (f32.const 0))
      (then
        (local.set $mag (call $m_exp (f32.mul (local.get $b) (call $m_log (local.get $a))))))
      (else (return (f32.const 0))))
    (if (f32.ne (local.get $mag) (local.get $mag)) (then (return (f32.const 0))))
    (if (local.get $neg) (then (local.set $mag (f32.neg (local.get $mag)))))
    (local.get $mag))
  (func $m_sinh (param $x f32) (result f32)
    (local $a f32)
    (local $b f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (local.set $a (call $m_exp (local.get $x)))
    (local.set $b (call $m_exp (f32.neg (local.get $x))))
    (f32.mul (f32.const 0.5) (f32.sub (local.get $a) (local.get $b))))
  (func $m_cosh (param $x f32) (result f32)
    (local $a f32)
    (local $b f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (local.set $a (call $m_exp (local.get $x)))
    (local.set $b (call $m_exp (f32.neg (local.get $x))))
    (f32.mul (f32.const 0.5) (f32.add (local.get $a) (local.get $b))))
  (func $m_tanh (param $x f32) (result f32)
    (local $e f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.gt (local.get $x) (f32.const 10)) (then (return (f32.const 1))))
    (if (f32.lt (local.get $x) (f32.const -10)) (then (return (f32.const -1))))
    (local.set $e (call $m_exp (f32.mul (f32.const 2) (local.get $x))))
    (f32.div (f32.sub (local.get $e) (f32.const 1)) (f32.add (local.get $e) (f32.const 1))))
  (func $m_hypot (param $x f32) (param $y f32) (result f32)
    (local $a f32)
    (local $ax f32)
    (local $ay f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $y) (local.get $y)) (then (return (f32.const 0))))
    (local.set $ax (f32.abs (local.get $x)))
    (local.set $ay (f32.abs (local.get $y)))
    (local.set $a (f32.max (local.get $ax) (local.get $ay)))
    (if (f32.eq (local.get $a) (f32.const 0)) (then (return (f32.const 0))))
    (local.set $ax (f32.div (local.get $ax) (local.get $a)))
    (local.set $ay (f32.div (local.get $ay) (local.get $a)))
    (f32.mul
      (local.get $a)
      (f32.sqrt
        (f32.add
          (f32.mul (local.get $ax) (local.get $ax))
          (f32.mul (local.get $ay) (local.get $ay))))))
"###;
/// Sampling, parameter, data, buffer, and deterministic noise helpers.
pub const RUNTIME_WAT: &str = r###"
  (func $wrap_idx (param $idx i32) (param $n i32) (param $mode i32) (result i32)
    (local $m i32)
    (local $period i32)
    (if (i32.le_s (local.get $n) (i32.const 0)) (then (return (i32.const 0))))
    (if (i32.eq (local.get $mode) (i32.const 1))
      (then
        (local.set $m (i32.rem_s (local.get $idx) (local.get $n)))
        (if (i32.lt_s (local.get $m) (i32.const 0))
          (then (local.set $m (i32.add (local.get $m) (local.get $n)))))
        (return (local.get $m))))
    (if (i32.eq (local.get $mode) (i32.const 2))
      (then
        (if (i32.le_s (local.get $n) (i32.const 1)) (then (return (i32.const 0))))
        (local.set $period (i32.sub (i32.mul (local.get $n) (i32.const 2)) (i32.const 2)))
        (local.set $m (i32.rem_s (local.get $idx) (local.get $period)))
        (if (i32.lt_s (local.get $m) (i32.const 0))
          (then (local.set $m (i32.add (local.get $m) (local.get $period)))))
        (if (i32.ge_s (local.get $m) (local.get $n))
          (then (local.set $m (i32.sub (local.get $period) (local.get $m)))))
        (return (local.get $m))))
    (if (i32.lt_s (local.get $idx) (i32.const 0)) (then (return (i32.const 0))))
    (if (i32.ge_s (local.get $idx) (local.get $n))
      (then (return (i32.sub (local.get $n) (i32.const 1)))))
    (local.get $idx))
  (func $texel8
    (param $ptr i32) (param $w i32) (param $iy i32) (param $ix i32) (param $ch i32)
    (result f32)
    (local $addr i32)
    (local.set $addr
      (i32.add
        (local.get $ptr)
        (i32.add
          (i32.shl (i32.add (i32.mul (local.get $iy) (local.get $w)) (local.get $ix)) (i32.const 2))
          (local.get $ch))))
    (f32.div (f32.convert_i32_u (i32.load8_u (local.get $addr))) (f32.const 255)))
  (func $texelf
    (param $ptr i32) (param $w i32) (param $iy i32) (param $ix i32) (param $ch i32)
    (result f32)
    (local $addr i32)
    (local.set $addr
      (i32.add
        (local.get $ptr)
        (i32.shl
          (i32.add (i32.shl (i32.add (i32.mul (local.get $iy) (local.get $w)) (local.get $ix)) (i32.const 2)) (local.get $ch))
          (i32.const 2))))
    (f32.load (local.get $addr)))
  (func $texel
    (param $ptr i32) (param $w i32) (param $iy i32) (param $ix i32) (param $fmt i32) (param $ch i32)
    (result f32)
    (if (result f32) (i32.eqz (local.get $fmt))
      (then (call $texel8 (local.get $ptr) (local.get $w) (local.get $iy) (local.get $ix) (local.get $ch)))
      (else (call $texelf (local.get $ptr) (local.get $w) (local.get $iy) (local.get $ix) (local.get $ch)))))
  (func $catmull (param $t f32) (param $k i32) (result f32)
    (local $t2 f32)
    (local $t3 f32)
    (local.set $t2 (f32.mul (local.get $t) (local.get $t)))
    (local.set $t3 (f32.mul (local.get $t2) (local.get $t)))
    (if (i32.eq (local.get $k) (i32.const -1))
      (then
        (return
          (f32.add
            (f32.add (f32.mul (f32.const -0.5) (local.get $t3)) (local.get $t2))
            (f32.mul (f32.const -0.5) (local.get $t))))))
    (if (i32.eq (local.get $k) (i32.const 0))
      (then
        (return
          (f32.add
            (f32.sub (f32.mul (f32.const 1.5) (local.get $t3)) (f32.mul (f32.const 2.5) (local.get $t2)))
            (f32.const 1)))))
    (if (i32.eq (local.get $k) (i32.const 1))
      (then
        (return
          (f32.add
            (f32.add (f32.mul (f32.const -1.5) (local.get $t3)) (f32.mul (f32.const 2) (local.get $t2)))
            (f32.mul (f32.const 0.5) (local.get $t))))))
    (if (i32.eq (local.get $k) (i32.const 2))
      (then
        (return
          (f32.sub
            (f32.mul (f32.const 0.5) (local.get $t3))
            (f32.mul (f32.const 0.5) (local.get $t2))))))
    (f32.const 0))
  (func $sample_nearest
    (param $ptr i32) (param $w i32) (param $h i32) (param $fmt i32)
    (param $cx f32) (param $cy f32) (param $wrap i32) (param $ch i32)
    (result f32)
    (local $ix i32)
    (local $iy i32)
    (local.set $ix (i32.trunc_sat_f32_s (f32.nearest (local.get $cx))))
    (local.set $iy (i32.trunc_sat_f32_s (f32.nearest (local.get $cy))))
    (local.set $ix (call $wrap_idx (local.get $ix) (local.get $w) (local.get $wrap)))
    (local.set $iy (call $wrap_idx (local.get $iy) (local.get $h) (local.get $wrap)))
    (call $texel (local.get $ptr) (local.get $w) (local.get $iy) (local.get $ix) (local.get $fmt) (local.get $ch)))
  (func $sample_bilinear
    (param $ptr i32) (param $w i32) (param $h i32) (param $fmt i32)
    (param $cx f32) (param $cy f32) (param $wrap i32) (param $ch i32)
    (result f32)
    (local $x0f f32)
    (local $y0f f32)
    (local $fx f32)
    (local $fy f32)
    (local $x0 i32)
    (local $x1 i32)
    (local $y0 i32)
    (local $y1 i32)
    (local $v00 f32)
    (local $v10 f32)
    (local $v01 f32)
    (local $v11 f32)
    (local $top f32)
    (local $bottom f32)
    (local.set $x0f (f32.floor (local.get $cx)))
    (local.set $y0f (f32.floor (local.get $cy)))
    (local.set $fx (f32.sub (local.get $cx) (local.get $x0f)))
    (local.set $fy (f32.sub (local.get $cy) (local.get $y0f)))
    (local.set $x0 (i32.trunc_sat_f32_s (local.get $x0f)))
    (local.set $y0 (i32.trunc_sat_f32_s (local.get $y0f)))
    (local.set $x1 (call $wrap_idx (i32.add (local.get $x0) (i32.const 1)) (local.get $w) (local.get $wrap)))
    (local.set $y1 (call $wrap_idx (i32.add (local.get $y0) (i32.const 1)) (local.get $h) (local.get $wrap)))
    (local.set $x0 (call $wrap_idx (local.get $x0) (local.get $w) (local.get $wrap)))
    (local.set $y0 (call $wrap_idx (local.get $y0) (local.get $h) (local.get $wrap)))
    (local.set $v00 (call $texel (local.get $ptr) (local.get $w) (local.get $y0) (local.get $x0) (local.get $fmt) (local.get $ch)))
    (local.set $v10 (call $texel (local.get $ptr) (local.get $w) (local.get $y0) (local.get $x1) (local.get $fmt) (local.get $ch)))
    (local.set $v01 (call $texel (local.get $ptr) (local.get $w) (local.get $y1) (local.get $x0) (local.get $fmt) (local.get $ch)))
    (local.set $v11 (call $texel (local.get $ptr) (local.get $w) (local.get $y1) (local.get $x1) (local.get $fmt) (local.get $ch)))
    (local.set $top (call $m_mix (local.get $v00) (local.get $v10) (local.get $fx)))
    (local.set $bottom (call $m_mix (local.get $v01) (local.get $v11) (local.get $fx)))
    (call $m_mix (local.get $top) (local.get $bottom) (local.get $fy)))
  (func $sample_bicubic
    (param $ptr i32) (param $w i32) (param $h i32) (param $fmt i32)
    (param $cx f32) (param $cy f32) (param $wrap i32) (param $ch i32)
    (result f32)
    (local $x0f f32)
    (local $y0f f32)
    (local $fx f32)
    (local $fy f32)
    (local $x0 i32)
    (local $y0 i32)
    (local $i i32)
    (local $j i32)
    (local $xi i32)
    (local $yi i32)
    (local $sum f32)
    (local.set $x0f (f32.floor (local.get $cx)))
    (local.set $y0f (f32.floor (local.get $cy)))
    (local.set $fx (f32.sub (local.get $cx) (local.get $x0f)))
    (local.set $fy (f32.sub (local.get $cy) (local.get $y0f)))
    (local.set $x0 (i32.trunc_sat_f32_s (local.get $x0f)))
    (local.set $y0 (i32.trunc_sat_f32_s (local.get $y0f)))
    (local.set $sum (f32.const 0))
    (local.set $i (i32.const -1))
    (block $done_i
      (loop $loop_i
        (br_if $done_i (i32.gt_s (local.get $i) (i32.const 2)))
        (local.set $j (i32.const -1))
        (block $done_j
          (loop $loop_j
            (br_if $done_j (i32.gt_s (local.get $j) (i32.const 2)))
            (local.set $xi
              (call $wrap_idx (i32.add (local.get $x0) (local.get $i)) (local.get $w) (local.get $wrap)))
            (local.set $yi
              (call $wrap_idx (i32.add (local.get $y0) (local.get $j)) (local.get $h) (local.get $wrap)))
            (local.set $sum
              (f32.add
                (local.get $sum)
                (f32.mul
                  (f32.mul
                    (call $catmull (local.get $fx) (local.get $i))
                    (call $catmull (local.get $fy) (local.get $j)))
                  (call $texel
                    (local.get $ptr) (local.get $w) (local.get $yi) (local.get $xi) (local.get $fmt) (local.get $ch)))))
            (local.set $j (i32.add (local.get $j) (i32.const 1)))
            (br $loop_j)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $loop_i)))
    (local.get $sum))
  (func $sample_tex
    (param $ptr i32) (param $w i32) (param $h i32) (param $fmt i32)
    (param $cx f32) (param $cy f32) (param $filter i32) (param $wrap i32) (param $ch i32)
    (result f32)
    (if (i32.eqz (local.get $ptr)) (then (return (f32.const 0))))
    (if (i32.le_s (local.get $w) (i32.const 0)) (then (return (f32.const 0))))
    (if (i32.le_s (local.get $h) (i32.const 0)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $cx) (local.get $cx)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $cy) (local.get $cy)) (then (return (f32.const 0))))
    (if (i32.eq (local.get $filter) (i32.const 1))
      (then
        (return
          (call $sample_bilinear
            (local.get $ptr) (local.get $w) (local.get $h) (local.get $fmt)
            (local.get $cx) (local.get $cy) (local.get $wrap) (local.get $ch)))))
    (if (i32.eq (local.get $filter) (i32.const 2))
      (then
        (return
          (call $sample_bicubic
            (local.get $ptr) (local.get $w) (local.get $h) (local.get $fmt)
            (local.get $cx) (local.get $cy) (local.get $wrap) (local.get $ch)))))
    (call $sample_nearest
      (local.get $ptr) (local.get $w) (local.get $h) (local.get $fmt)
      (local.get $cx) (local.get $cy) (local.get $wrap) (local.get $ch)))
  (func $sample_desc
    (param $desc i32) (param $cx f32) (param $cy f32)
    (param $filter i32) (param $wrap i32) (param $ch i32)
    (result f32)
    (local $addr i32)
    (if (i32.eqz (i32.gt_u (global.get $input_count) (local.get $desc)))
      (then (return (f32.const 0))))
    (if (i32.eqz (global.get $inputs_ptr)) (then (return (f32.const 0))))
    (local.set $addr
      (i32.add (global.get $inputs_ptr) (i32.shl (local.get $desc) (i32.const 5))))
    (if (i32.eqz (i32.and (i32.load offset=24 (local.get $addr)) (i32.const 1)))
      (then (return (f32.const 0))))
    (if (i32.ne (i32.load offset=16 (local.get $addr)) (i32.const 0))
      (then (return (f32.const 0))))
    (call $sample_tex
      (i32.load offset=0 (local.get $addr))
      (i32.load offset=8 (local.get $addr))
      (i32.load offset=12 (local.get $addr))
      (i32.const 0)
      (local.get $cx) (local.get $cy) (local.get $filter) (local.get $wrap) (local.get $ch)))
  (func $input_image_addr (param $desc i32) (result i32)
    (local $addr i32)
    (if (i32.eqz (i32.gt_u (global.get $input_count) (local.get $desc)))
      (then (return (i32.const 0))))
    (if (i32.eqz (global.get $inputs_ptr)) (then (return (i32.const 0))))
    (local.set $addr
      (i32.add (global.get $inputs_ptr) (i32.shl (local.get $desc) (i32.const 5))))
    (if (i32.eqz (i32.and (i32.load offset=24 (local.get $addr)) (i32.const 1)))
      (then (return (i32.const 0))))
    (if (i32.ne (i32.load offset=16 (local.get $addr)) (i32.const 0))
      (then (return (i32.const 0))))
    (local.get $addr))
  (func $input_available (param $desc i32) (result i32)
    (i32.ne (call $input_image_addr (local.get $desc)) (i32.const 0)))
  (func $input_width (param $desc i32) (result f32)
    (local $addr i32)
    (local.set $addr (call $input_image_addr (local.get $desc)))
    (if (i32.eqz (local.get $addr)) (then (return (f32.const 0))))
    (f32.convert_i32_u (i32.load offset=8 (local.get $addr))))
  (func $input_height (param $desc i32) (result f32)
    (local $addr i32)
    (local.set $addr (call $input_image_addr (local.get $desc)))
    (if (i32.eqz (local.get $addr)) (then (return (f32.const 0))))
    (f32.convert_i32_u (i32.load offset=12 (local.get $addr))))
  (func $buf_read (param $base i32) (param $size i32) (param $idx f32) (result f32)
    (local $i i32)
    (if (f32.ne (local.get $idx) (local.get $idx)) (then (return (f32.const 0))))
    (local.set $i (i32.trunc_sat_f32_s (local.get $idx)))
    (if (i32.lt_s (local.get $i) (i32.const 0)) (then (return (f32.const 0))))
    (if (i32.ge_s (local.get $i) (local.get $size)) (then (return (f32.const 0))))
    (f32.load (i32.add (local.get $base) (i32.shl (local.get $i) (i32.const 2)))))
  (func $buf_write (param $base i32) (param $size i32) (param $idx f32) (param $value f32)
    (local $i i32)
    (if (f32.ne (local.get $idx) (local.get $idx)) (then (return)))
    (local.set $i (i32.trunc_sat_f32_s (local.get $idx)))
    (if (i32.lt_s (local.get $i) (i32.const 0)) (then (return)))
    (if (i32.ge_s (local.get $i) (local.get $size)) (then (return)))
    (f32.store
      (i32.add (local.get $base) (i32.shl (local.get $i) (i32.const 2)))
      (local.get $value)))
  (func $data_addr (param $desc i32) (result i32)
    (if (i32.eqz (i32.gt_u (global.get $input_count) (local.get $desc)))
      (then (return (i32.const 0))))
    (if (i32.eqz (global.get $inputs_ptr)) (then (return (i32.const 0))))
    (if (i32.eqz (i32.and (i32.load offset=24 (i32.add (global.get $inputs_ptr) (i32.shl (local.get $desc) (i32.const 5)))) (i32.const 1)))
      (then (return (i32.const 0))))
    (if (i32.ne (i32.load offset=16 (i32.add (global.get $inputs_ptr) (i32.shl (local.get $desc) (i32.const 5)))) (i32.const -1))
      (then (return (i32.const 0))))
    (i32.add (global.get $inputs_ptr) (i32.shl (local.get $desc) (i32.const 5))))
  (func $data_len (param $desc i32) (result f32)
    (local $addr i32)
    (local.set $addr (call $data_addr (local.get $desc)))
    (if (i32.eqz (local.get $addr)) (then (return (f32.const 0))))
    (f32.convert_i32_u (i32.load offset=4 (local.get $addr))))
  (func $data_u8 (param $desc i32) (param $idx f32) (result f32)
    (local $i i32)
    (local $addr i32)
    (local $len i32)
    (if (f32.ne (local.get $idx) (local.get $idx)) (then (return (f32.const 0))))
    (local.set $i (i32.trunc_sat_f32_s (local.get $idx)))
    (if (i32.lt_s (local.get $i) (i32.const 0)) (then (return (f32.const 0))))
    (local.set $addr (call $data_addr (local.get $desc)))
    (if (i32.eqz (local.get $addr)) (then (return (f32.const 0))))
    (local.set $len (i32.load offset=4 (local.get $addr)))
    (if (i32.ge_u (local.get $i) (local.get $len)) (then (return (f32.const 0))))
    (f32.convert_i32_u
      (i32.load8_u (i32.add (i32.load offset=0 (local.get $addr)) (local.get $i)))))
  (func $data_f32 (param $desc i32) (param $idx f32) (result f32)
    (local $i i32)
    (local $addr i32)
    (local $len i32)
    (if (f32.ne (local.get $idx) (local.get $idx)) (then (return (f32.const 0))))
    (local.set $i (i32.trunc_sat_f32_s (local.get $idx)))
    (if (i32.lt_s (local.get $i) (i32.const 0)) (then (return (f32.const 0))))
    (local.set $addr (call $data_addr (local.get $desc)))
    (if (i32.eqz (local.get $addr)) (then (return (f32.const 0))))
    (local.set $len (i32.load offset=4 (local.get $addr)))
    (if (i32.ge_u (local.get $i) (i32.shr_u (local.get $len) (i32.const 2)))
      (then (return (f32.const 0))))
    (f32.load
      (i32.add
        (i32.load offset=0 (local.get $addr))
        (i32.shl (local.get $i) (i32.const 2)))))
  (func $curve_eval (param $ptr i32) (param $t f32) (result f32)
    (local $count i32)
    (local $i i32)
    (local $x0 f32)
    (local $y0 f32)
    (local $x1 f32)
    (local $y1 f32)
    (local $addr i32)
    (if (f32.ne (local.get $t) (local.get $t)) (then (return (f32.const 0))))
    (local.set $count (i32.load offset=0 (local.get $ptr)))
    (if (i32.lt_s (local.get $count) (i32.const 0)) (then (local.set $count (i32.const 0))))
    (if (i32.gt_s (local.get $count) (i32.const 16)) (then (local.set $count (i32.const 16))))
    (if (i32.eqz (local.get $count)) (then (return (f32.const 0))))
    (local.set $x0 (f32.load offset=4 (local.get $ptr)))
    (local.set $y0 (f32.load offset=8 (local.get $ptr)))
    (if (f32.le (local.get $t) (local.get $x0)) (then (return (local.get $y0))))
    (local.set $i (i32.const 1))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_s (local.get $i) (local.get $count)))
        (local.set $addr
          (i32.add (local.get $ptr) (i32.add (i32.const 4) (i32.shl (local.get $i) (i32.const 3)))))
        (local.set $x1 (f32.load offset=0 (local.get $addr)))
        (local.set $y1 (f32.load offset=4 (local.get $addr)))
        (if (f32.le (local.get $t) (local.get $x1))
          (then
            (if (f32.le (local.get $x1) (local.get $x0)) (then (return (local.get $y1))))
            (return
              (f32.add
                (local.get $y0)
                (f32.mul
                  (f32.sub (local.get $y1) (local.get $y0))
                  (f32.div
                    (f32.sub (local.get $t) (local.get $x0))
                    (f32.sub (local.get $x1) (local.get $x0))))))))
        (local.set $x0 (local.get $x1))
        (local.set $y0 (local.get $y1))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $loop)))
    (local.get $y0))
  (func $gradient_channel (param $ptr i32) (param $t f32) (param $ch i32) (result f32)
    (local $count i32)
    (local $i i32)
    (local $addr i32)
    (local $coff i32)
    (local $p0 f32)
    (local $c0 f32)
    (local $p1 f32)
    (local $c1 f32)
    (if (f32.ne (local.get $t) (local.get $t)) (then (return (f32.const 0))))
    (local.set $count (i32.load offset=0 (local.get $ptr)))
    (if (i32.lt_s (local.get $count) (i32.const 0)) (then (local.set $count (i32.const 0))))
    (if (i32.gt_s (local.get $count) (i32.const 8)) (then (local.set $count (i32.const 8))))
    (if (i32.eqz (local.get $count)) (then (return (f32.const 0))))
    (local.set $coff (i32.add (i32.const 4) (i32.shl (local.get $ch) (i32.const 2))))
    (local.set $addr (i32.add (local.get $ptr) (i32.const 4)))
    (local.set $p0 (f32.load offset=0 (local.get $addr)))
    (local.set $c0 (f32.load (i32.add (local.get $addr) (local.get $coff))))
    (if (f32.le (local.get $t) (local.get $p0)) (then (return (local.get $c0))))
    (local.set $i (i32.const 1))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_s (local.get $i) (local.get $count)))
        (local.set $addr (i32.add (local.get $ptr) (i32.add (i32.const 4) (i32.mul (local.get $i) (i32.const 20)))))
        (local.set $p1 (f32.load offset=0 (local.get $addr)))
        (local.set $c1 (f32.load (i32.add (local.get $addr) (local.get $coff))))
        (if (f32.le (local.get $t) (local.get $p1))
          (then
            (if (f32.le (local.get $p1) (local.get $p0)) (then (return (local.get $c1))))
            (return
              (f32.add
                (local.get $c0)
                (f32.mul
                  (f32.sub (local.get $c1) (local.get $c0))
                  (f32.div
                    (f32.sub (local.get $t) (local.get $p0))
                    (f32.sub (local.get $p1) (local.get $p0))))))))
        (local.set $p0 (local.get $p1))
        (local.set $c0 (local.get $c1))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $loop)))
    (local.get $c0))
  (func $lut_channel (param $ptr i32) (param $t f32) (param $ch i32) (result f32)
    (local $pos f32)
    (local $idxf f32)
    (local $frac f32)
    (local $idx i32)
    (local $addr i32)
    (local $a f32)
    (local $b f32)
    (if (f32.ne (local.get $t) (local.get $t)) (then (return (f32.const 0))))
    (local.set $t (f32.min (f32.max (local.get $t) (f32.const 0)) (f32.const 1)))
    (local.set $pos (f32.mul (local.get $t) (f32.const 63)))
    (local.set $idxf (f32.floor (local.get $pos)))
    (local.set $frac (f32.sub (local.get $pos) (local.get $idxf)))
    (local.set $idx (i32.trunc_sat_f32_s (local.get $idxf)))
    (if (i32.lt_s (local.get $idx) (i32.const 0)) (then (local.set $idx (i32.const 0))))
    (if (i32.gt_s (local.get $idx) (i32.const 62)) (then (local.set $idx (i32.const 62))))
    (local.set $addr
      (i32.add
        (local.get $ptr)
        (i32.add (i32.shl (local.get $idx) (i32.const 4)) (i32.shl (local.get $ch) (i32.const 2)))))
    (local.set $a (f32.load offset=0 (local.get $addr)))
    (local.set $b (f32.load offset=16 (local.get $addr)))
    (call $m_mix (local.get $a) (local.get $b) (local.get $frac)))
  (func $matrix_m (param $ptr i32) (param $row f32) (param $col f32) (result f32)
    (local $r i32)
    (local $c i32)
    (if (f32.ne (local.get $row) (local.get $row)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $col) (local.get $col)) (then (return (f32.const 0))))
    (local.set $r (i32.trunc_sat_f32_s (local.get $row)))
    (local.set $c (i32.trunc_sat_f32_s (local.get $col)))
    (if (i32.lt_s (local.get $r) (i32.const 0)) (then (return (f32.const 0))))
    (if (i32.gt_s (local.get $r) (i32.const 3)) (then (return (f32.const 0))))
    (if (i32.lt_s (local.get $c) (i32.const 0)) (then (return (f32.const 0))))
    (if (i32.gt_s (local.get $c) (i32.const 3)) (then (return (f32.const 0))))
    (f32.load
      (i32.add
        (local.get $ptr)
        (i32.shl (i32.add (i32.shl (local.get $r) (i32.const 2)) (local.get $c)) (i32.const 2)))))
  (func $path_count (param $ptr i32) (result f32)
    (local $count i32)
    (local.set $count (i32.load offset=0 (local.get $ptr)))
    (if (i32.lt_s (local.get $count) (i32.const 0)) (then (local.set $count (i32.const 0))))
    (if (i32.gt_s (local.get $count) (i32.const 64)) (then (local.set $count (i32.const 64))))
    (f32.convert_i32_s (local.get $count)))
  (func $path_coord (param $ptr i32) (param $idx f32) (param $axis i32) (result f32)
    (local $i i32)
    (local $count i32)
    (if (f32.ne (local.get $idx) (local.get $idx)) (then (return (f32.const 0))))
    (local.set $i (i32.trunc_sat_f32_s (local.get $idx)))
    (local.set $count (i32.load offset=0 (local.get $ptr)))
    (if (i32.lt_s (local.get $count) (i32.const 0)) (then (local.set $count (i32.const 0))))
    (if (i32.gt_s (local.get $count) (i32.const 64)) (then (local.set $count (i32.const 64))))
    (if (i32.lt_s (local.get $i) (i32.const 0)) (then (return (f32.const 0))))
    (if (i32.ge_s (local.get $i) (local.get $count)) (then (return (f32.const 0))))
    (f32.load
      (i32.add
        (local.get $ptr)
        (i32.add
          (i32.add (i32.const 4) (i32.shl (local.get $i) (i32.const 3)))
          (i32.shl (local.get $axis) (i32.const 2))))))
  (func $mix32 (param $x i32) (result i32)
    (local $v i32)
    (local.set $v (local.get $x))
    (local.set $v (i32.xor (local.get $v) (i32.shr_u (local.get $v) (i32.const 16))))
    (local.set $v (i32.mul (local.get $v) (i32.const 0x7feb352d)))
    (local.set $v (i32.xor (local.get $v) (i32.shr_u (local.get $v) (i32.const 15))))
    (local.set $v (i32.mul (local.get $v) (i32.const 0x846ca68b)))
    (i32.xor (local.get $v) (i32.shr_u (local.get $v) (i32.const 16))))
  (func $lhash (param $a i32) (param $b i32) (param $c i32) (result i32)
    (call $mix32
      (i32.xor
        (local.get $a)
        (call $mix32
          (i32.xor
            (local.get $b)
            (call $mix32 (i32.xor (local.get $c) (i32.const 0x9e3779b9))))))))
  (func $unit (param $h i32) (result f32)
    (f32.div
      (f32.convert_i32_u (i32.shr_u (local.get $h) (i32.const 8)))
      (f32.const 16777216)))
  (func $hash1 (param $x f32) (result f32)
    (call $unit
      (call $mix32
        (i32.xor (i32.reinterpret_f32 (local.get $x)) (i32.const 0x9e3779b9)))))
  (func $hash2 (param $x f32) (param $y f32) (result f32)
    (call $unit
      (call $mix32
        (i32.xor
          (i32.reinterpret_f32 (local.get $x))
          (call $mix32
            (i32.xor (i32.reinterpret_f32 (local.get $y)) (i32.const 0x85ebca6b)))))))
  (func $hash3 (param $x f32) (param $y f32) (param $z f32) (result f32)
    (call $unit
      (call $lhash
        (i32.reinterpret_f32 (local.get $x))
        (i32.reinterpret_f32 (local.get $y))
        (i32.reinterpret_f32 (local.get $z)))))
  (func $noise1 (param $x f32) (param $seed f32) (result f32)
    (local $ix i32)
    (local $seed_i i32)
    (local $fx f32)
    (local $u f32)
    (local $a f32)
    (local $b f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (local.set $fx (f32.floor (local.get $x)))
    (local.set $ix (i32.trunc_sat_f32_s (local.get $fx)))
    (local.set $fx (f32.sub (local.get $x) (local.get $fx)))
    (local.set $u
      (f32.mul
        (f32.mul (local.get $fx) (local.get $fx))
        (f32.sub (f32.const 3) (f32.mul (f32.const 2) (local.get $fx)))))
    (local.set $seed_i (i32.reinterpret_f32 (local.get $seed)))
    (local.set $a (call $unit (call $lhash (local.get $ix) (i32.const 0) (local.get $seed_i))))
    (local.set $b
      (call $unit
        (call $lhash (i32.add (local.get $ix) (i32.const 1)) (i32.const 0) (local.get $seed_i))))
    (call $m_mix (local.get $a) (local.get $b) (local.get $u)))
  (func $noise2 (param $x f32) (param $y f32) (param $seed f32) (result f32)
    (local $ix i32)
    (local $iy i32)
    (local $seed_i i32)
    (local $fx f32)
    (local $fy f32)
    (local $u f32)
    (local $v f32)
    (local $a f32)
    (local $b f32)
    (local $c f32)
    (local $d f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $y) (local.get $y)) (then (return (f32.const 0))))
    (local.set $fx (f32.floor (local.get $x)))
    (local.set $fy (f32.floor (local.get $y)))
    (local.set $ix (i32.trunc_sat_f32_s (local.get $fx)))
    (local.set $iy (i32.trunc_sat_f32_s (local.get $fy)))
    (local.set $fx (f32.sub (local.get $x) (local.get $fx)))
    (local.set $fy (f32.sub (local.get $y) (local.get $fy)))
    (local.set $u
      (f32.mul
        (f32.mul (local.get $fx) (local.get $fx))
        (f32.sub (f32.const 3) (f32.mul (f32.const 2) (local.get $fx)))))
    (local.set $v
      (f32.mul
        (f32.mul (local.get $fy) (local.get $fy))
        (f32.sub (f32.const 3) (f32.mul (f32.const 2) (local.get $fy)))))
    (local.set $seed_i (i32.reinterpret_f32 (local.get $seed)))
    (local.set $a (call $unit (call $lhash (local.get $ix) (local.get $iy) (local.get $seed_i))))
    (local.set $b
      (call $unit
        (call $lhash (i32.add (local.get $ix) (i32.const 1)) (local.get $iy) (local.get $seed_i))))
    (local.set $c
      (call $unit
        (call $lhash (local.get $ix) (i32.add (local.get $iy) (i32.const 1)) (local.get $seed_i))))
    (local.set $d
      (call $unit
        (call $lhash (i32.add (local.get $ix) (i32.const 1)) (i32.add (local.get $iy) (i32.const 1)) (local.get $seed_i))))
    (call $m_mix
      (call $m_mix (local.get $a) (local.get $b) (local.get $u))
      (call $m_mix (local.get $c) (local.get $d) (local.get $u))
      (local.get $v)))
  (func $noise3 (param $x f32) (param $y f32) (param $z f32) (param $seed f32) (result f32)
    (local $ix i32)
    (local $iy i32)
    (local $iz i32)
    (local $seed_i i32)
    (local $fx f32)
    (local $fy f32)
    (local $fz f32)
    (local $u f32)
    (local $v f32)
    (local $w f32)
    (local $a f32)
    (local $b f32)
    (local $c f32)
    (local $d f32)
    (local $e f32)
    (local $g f32)
    (local $h f32)
    (local $i f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $y) (local.get $y)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $z) (local.get $z)) (then (return (f32.const 0))))
    (local.set $fx (f32.floor (local.get $x)))
    (local.set $fy (f32.floor (local.get $y)))
    (local.set $fz (f32.floor (local.get $z)))
    (local.set $ix (i32.trunc_sat_f32_s (local.get $fx)))
    (local.set $iy (i32.trunc_sat_f32_s (local.get $fy)))
    (local.set $iz (i32.trunc_sat_f32_s (local.get $fz)))
    (local.set $fx (f32.sub (local.get $x) (local.get $fx)))
    (local.set $fy (f32.sub (local.get $y) (local.get $fy)))
    (local.set $fz (f32.sub (local.get $z) (local.get $fz)))
    (local.set $u
      (f32.mul
        (f32.mul (local.get $fx) (local.get $fx))
        (f32.sub (f32.const 3) (f32.mul (f32.const 2) (local.get $fx)))))
    (local.set $v
      (f32.mul
        (f32.mul (local.get $fy) (local.get $fy))
        (f32.sub (f32.const 3) (f32.mul (f32.const 2) (local.get $fy)))))
    (local.set $w
      (f32.mul
        (f32.mul (local.get $fz) (local.get $fz))
        (f32.sub (f32.const 3) (f32.mul (f32.const 2) (local.get $fz)))))
    (local.set $seed_i (i32.reinterpret_f32 (local.get $seed)))
    (local.set $a (call $unit (call $lhash (local.get $ix) (local.get $iy) (local.get $iz))))
    (local.set $b (call $unit (call $lhash (i32.add (local.get $ix) (i32.const 1)) (local.get $iy) (local.get $iz))))
    (local.set $c (call $unit (call $lhash (local.get $ix) (i32.add (local.get $iy) (i32.const 1)) (local.get $iz))))
    (local.set $d (call $unit (call $lhash (i32.add (local.get $ix) (i32.const 1)) (i32.add (local.get $iy) (i32.const 1)) (local.get $iz))))
    (local.set $e (call $unit (call $lhash (local.get $ix) (local.get $iy) (i32.add (local.get $iz) (i32.const 1)))))
    (local.set $g (call $unit (call $lhash (i32.add (local.get $ix) (i32.const 1)) (local.get $iy) (i32.add (local.get $iz) (i32.const 1)))))
    (local.set $h (call $unit (call $lhash (local.get $ix) (i32.add (local.get $iy) (i32.const 1)) (i32.add (local.get $iz) (i32.const 1)))))
    (local.set $i (call $unit (call $lhash (i32.add (local.get $ix) (i32.const 1)) (i32.add (local.get $iy) (i32.const 1)) (i32.add (local.get $iz) (i32.const 1)))))
    (call $m_mix
      (call $m_mix
        (call $m_mix (local.get $a) (local.get $b) (local.get $u))
        (call $m_mix (local.get $c) (local.get $d) (local.get $u))
        (local.get $v))
      (call $m_mix
        (call $m_mix (local.get $e) (local.get $g) (local.get $u))
        (call $m_mix (local.get $h) (local.get $i) (local.get $u))
        (local.get $v))
      (local.get $w)))
  (func $fbm2
    (param $x f32) (param $y f32) (param $seed f32) (param $octaves f32)
    (result f32)
    (local $n i32)
    (local $i i32)
    (local $sum f32)
    (local $norm f32)
    (local $amp f32)
    (local $freq f32)
    (local $s f32)
    (if (f32.ne (local.get $octaves) (local.get $octaves)) (then (return (f32.const 0))))
    (local.set $n (i32.trunc_sat_f32_s (local.get $octaves)))
    (if (i32.lt_s (local.get $n) (i32.const 1)) (then (local.set $n (i32.const 1))))
    (if (i32.gt_s (local.get $n) (i32.const 8)) (then (local.set $n (i32.const 8))))
    (local.set $sum (f32.const 0))
    (local.set $norm (f32.const 0))
    (local.set $amp (f32.const 1))
    (local.set $freq (f32.const 1))
    (local.set $i (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_s (local.get $i) (local.get $n)))
        (local.set $s (f32.add (local.get $seed) (f32.convert_i32_s (local.get $i))))
        (local.set $sum
          (f32.add
            (local.get $sum)
            (f32.mul
              (local.get $amp)
              (call $noise2
                (f32.mul (local.get $x) (local.get $freq))
                (f32.mul (local.get $y) (local.get $freq))
                (local.get $s)))))
        (local.set $norm (f32.add (local.get $norm) (local.get $amp)))
        (local.set $amp (f32.mul (local.get $amp) (f32.const 0.5)))
        (local.set $freq (f32.mul (local.get $freq) (f32.const 2)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $loop)))
    (f32.div (local.get $sum) (local.get $norm)))
  (func $fbm3
    (param $x f32) (param $y f32) (param $z f32) (param $seed f32) (param $octaves f32)
    (result f32)
    (local $n i32)
    (local $i i32)
    (local $sum f32)
    (local $norm f32)
    (local $amp f32)
    (local $freq f32)
    (local $s f32)
    (if (f32.ne (local.get $octaves) (local.get $octaves)) (then (return (f32.const 0))))
    (local.set $n (i32.trunc_sat_f32_s (local.get $octaves)))
    (if (i32.lt_s (local.get $n) (i32.const 1)) (then (local.set $n (i32.const 1))))
    (if (i32.gt_s (local.get $n) (i32.const 8)) (then (local.set $n (i32.const 8))))
    (local.set $sum (f32.const 0))
    (local.set $norm (f32.const 0))
    (local.set $amp (f32.const 1))
    (local.set $freq (f32.const 1))
    (local.set $i (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_s (local.get $i) (local.get $n)))
        (local.set $s (f32.add (local.get $seed) (f32.convert_i32_s (local.get $i))))
        (local.set $sum
          (f32.add
            (local.get $sum)
            (f32.mul
              (local.get $amp)
              (call $noise3
                (f32.mul (local.get $x) (local.get $freq))
                (f32.mul (local.get $y) (local.get $freq))
                (f32.mul (local.get $z) (local.get $freq))
                (local.get $s)))))
        (local.set $norm (f32.add (local.get $norm) (local.get $amp)))
        (local.set $amp (f32.mul (local.get $amp) (f32.const 0.5)))
        (local.set $freq (f32.mul (local.get $freq) (f32.const 2)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $loop)))
    (f32.div (local.get $sum) (local.get $norm)))
  (func $worley2 (param $x f32) (param $y f32) (param $seed f32) (result f32)
    (local $cx i32)
    (local $cy i32)
    (local $seed_i i32)
    (local $dx i32)
    (local $dy i32)
    (local $cellx i32)
    (local $celly i32)
    (local $h1 i32)
    (local $h2 i32)
    (local $fx f32)
    (local $fy f32)
    (local $min_d f32)
    (local $px f32)
    (local $py f32)
    (local $ex f32)
    (local $ey f32)
    (local $d f32)
    (if (f32.ne (local.get $x) (local.get $x)) (then (return (f32.const 0))))
    (if (f32.ne (local.get $y) (local.get $y)) (then (return (f32.const 0))))
    (local.set $cx (i32.trunc_sat_f32_s (f32.floor (local.get $x))))
    (local.set $cy (i32.trunc_sat_f32_s (f32.floor (local.get $y))))
    (local.set $seed_i (i32.reinterpret_f32 (local.get $seed)))
    (local.set $min_d (f32.const 1e30))
    (local.set $dy (i32.const -1))
    (block $done_y
      (loop $loop_y
        (br_if $done_y (i32.gt_s (local.get $dy) (i32.const 1)))
        (local.set $dx (i32.const -1))
        (block $done_x
          (loop $loop_x
            (br_if $done_x (i32.gt_s (local.get $dx) (i32.const 1)))
            (local.set $cellx (i32.add (local.get $cx) (local.get $dx)))
            (local.set $celly (i32.add (local.get $cy) (local.get $dy)))
            (local.set $h1 (call $lhash (local.get $cellx) (local.get $celly) (local.get $seed_i)))
            (local.set $h2
              (call $lhash
                (i32.add (local.get $cellx) (i32.const 101))
                (i32.add (local.get $celly) (i32.const 37))
                (i32.xor (local.get $seed_i) (i32.const 0x5bd1e995))))
            (local.set $fx (call $unit (local.get $h1)))
            (local.set $fy (call $unit (local.get $h2)))
            (local.set $px (f32.add (f32.convert_i32_s (local.get $cellx)) (local.get $fx)))
            (local.set $py (f32.add (f32.convert_i32_s (local.get $celly)) (local.get $fy)))
            (local.set $ex (f32.sub (local.get $x) (local.get $px)))
            (local.set $ey (f32.sub (local.get $y) (local.get $py)))
            (local.set $d (f32.add (f32.mul (local.get $ex) (local.get $ex)) (f32.mul (local.get $ey) (local.get $ey))))
            (if (f32.lt (local.get $d) (local.get $min_d)) (then (local.set $min_d (local.get $d))))
            (local.set $dx (i32.add (local.get $dx) (i32.const 1)))
            (br $loop_x)))
        (local.set $dy (i32.add (local.get $dy) (i32.const 1)))
        (br $loop_y)))
    (f32.sqrt (local.get $min_d)))
"###;

/// Audio-only runtime helpers appended to audio effect modules.
pub const AUDIO_WAT: &str = r###"
  (func $input_at (param $ch f32) (param $frame f32) (result f32)
    (local $c i32)
    (local $f i32)
    (if (i32.eqz
          (i32.and
            (f32.ge (local.get $ch) (f32.const 0))
            (f32.lt (local.get $ch) (f32.convert_i32_u (global.get $channels)))))
      (then (return (f32.const 0))))
    (if (i32.eqz
          (i32.and
            (f32.ge (local.get $frame) (f32.const 0))
            (f32.lt (local.get $frame) (f32.convert_i32_u (global.get $frames)))))
      (then (return (f32.const 0))))
    (local.set $c (i32.trunc_sat_f32_s (local.get $ch)))
    (local.set $f (i32.trunc_sat_f32_s (local.get $frame)))
    (f32.load
      (i32.add
        (global.get $in_ptr)
        (i32.shl
          (i32.add
            (i32.mul (local.get $f) (global.get $channels))
            (local.get $c))
          (i32.const 2)))))
"###;