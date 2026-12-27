# AION Robotics, Hard Real-Time (`#JOB:RT`), ESP32 & Embedded (`references/robotics_and_rt.md`)

Read this reference when building or modifying `#JOB:RT` control loops, `#USE "aion/robotics"`, `aion_build_rt`, `aion_build_esp32`, `aion_build_embedded`, C99 RT `#EXT` drivers (`aion/can`, `aion/mavlink`, `aion/ros2`), `aion/esp32-*`, or `aion rt bench`/`monitor`.

## 1. Hard Real-Time Control Loops (`#JOB:RT`)
```aion
#USE "aion/robotics"

#S_target:f64 = 1.0
#S_pos:f64 = 0.0
#S_pid_int:f64 = 0.0
#S_pid_err:f64 = 0.0

#FN_estop() -> void {
  // Safe shutdown / zero actuator commands
}

#JOB_ctrl:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:20, max_misses:3, on_fault:#FN_estop] {
  let step = #FN_pid_step(#S_target, #S_pos, 2.0, 0.1, 0.05, ctx.dt_s(), #S_pid_int, #S_pid_err, -10.0, 10.0)
  #S_pid_int = step.integral
  #S_pid_err = step.prev_err
}
```
- **Properties:** `hz`, `deadline_us`, `watchdog_ms`, `core`, `priority`, `max_misses`, `on_fault` (mandatory E-STOP `#FN`).
- **RT cycle clock:** `ctx.tick()`, `ctx.dt_s()`, `ctx.overruns()`.
- **Persistent zero-heap state:** `#JOB:RT` can read/mutate zero-heap `#S_*` signals (`i32`, `i64`, `u64`, `f64`, `bool`, `#E_*`, fixed `#M_*`).
- **Static safety checks (`aion-checker`):**
  - `E_RT_HEAP_ALLOC` — rejects heap allocations inside `#JOB:RT`.
  - `E_RT_BLOCKING_CALL` — rejects blocking or non-`rt_safe` calls.
  - `E_RT_UNBOUNDED_LOOP` — rejects unbounded loops.
  - `E_RT_MISSING_FAULT_HANDLER` — requires `on_fault:#FN_*`.

## 2. Standard Robotics Library (`#USE "aion/robotics"`)
100% pure AION, zero-heap, `rt_safe`. Verified against `stdlib/robotics.aion`:

### Models (`#M_*`)
- `#M_Pose3D{x, y, z, roll, pitch, yaw}`
- `#M_Pose2D{x, y, theta}`
- `#M_Quat{w, x, y, z}`
- `#M_PidState{integral, prev_err, output}`
- `#M_ScaraJoints{q1, q2, d3, q4, reachable:bool}`
- `#M_PumaJoints{q1, q2, q3, reachable:bool}`
- `#M_QuadMixer{m1, m2, m3, m4}`
- `#M_WheelVel{left, right}`
- `#M_MecanumVel{fl, fr, rl, rr}`
- `#M_Kalman1D{x, p, k}`

### Functions (`#FN_*`)
- **Control, Filtering & Safety:**
  - `#FN_wrap_angle(rad) -> f64`
  - `#FN_slew_limit(current, target, max_rate, dt) -> f64`
  - `#FN_comp_filter(angle, gyro_rate, accel_angle, alpha, dt) -> f64`
  - `#FN_kalman_1d_step(x, p, z, q, r) -> #M_Kalman1D`
  - `#FN_pid_step(setpoint, measured, kp, ki, kd, dt, prev_integral, prev_err, out_min, out_max) -> #M_PidState`
  - `#FN_joint_limit_clamp(q, q_min, q_max, margin) -> f64`
  - `#FN_in_geofence(x, y, z, max_radius, max_alt) -> bool`
- **Trajectory Planning (`MoveJ` / `MoveL`):**
  - `#FN_traj_cubic(q0, q1, t, duration) -> f64`
  - `#FN_traj_quintic(q0, q1, t, duration) -> f64`
  - `#FN_traj_trapezoid(q0, q1, t, v_max, a_max) -> f64`
- **Orientation & Quaternions:**
  - `#FN_euler_to_quat(roll, pitch, yaw) -> #M_Quat`
  - `#FN_quat_norm(w, x, y, z) -> #M_Quat`
  - `#FN_quat_mul(a:#M_Quat, b:#M_Quat) -> #M_Quat`
  - `#FN_quat_slerp(a:#M_Quat, b:#M_Quat, t) -> #M_Quat`
  - `#FN_quat_to_euler(q:#M_Quat) -> #M_Pose3D`
- **Manipulator Kinematics (SCARA 4-DOF & PUMA 3-DOF):**
  - `#FN_scara_fk(q1, q2, d3, q4, l1, l2) -> #M_Pose3D`
  - `#FN_scara_ik(x, y, z, yaw, l1, l2, elbow_up:bool) -> #M_ScaraJoints`
  - `#FN_puma_fk(q1, q2, q3, d1, l2, l3) -> #M_Pose3D`
  - `#FN_puma_ik(x, y, z, d1, l2, l3, elbow_up:bool) -> #M_PumaJoints`
- **Mobile Robots & Quadrotor:**
  - `#FN_diff_drive_ik(v, omega, wheel_base, wheel_radius) -> #M_WheelVel`
  - `#FN_diff_drive_fk(w_left, w_right, wheel_base, wheel_radius, x, y, theta, dt) -> #M_Pose2D`
  - `#FN_mecanum_ik(vx, vy, omega, lx, ly, wheel_radius) -> #M_MecanumVel`
  - `#FN_quad_mix_x(throttle, roll, pitch, yaw) -> #M_QuadMixer`

## 3. Target Builds (RT, ESP32, Bare-GPU Embedded)
- **Hard Real-Time C99 (`aion_build_rt`):**
  - `aion build rt [--target linux-rt|zephyr] [file.aion] [--out <dir>]`
  - Emits zero-warning, zero-heap C99 with per-job SPSC lock-free Seqlock shared memory (`aion_rt_shm.h`: `AionRtTelem` + `AionRtCmd`) and single-owner `/dev/watchdog` Magic Close `'V'`.
  - Links C99 `#EXT` robotics drivers:
    - `aion/can` — SocketCAN / CANopen deterministic driver.
    - `aion/mavlink` — MAVLink v2 UDP/serial driver for PX4/ArduPilot UAVs.
    - `aion/ros2` — ROS 2 / micro-ROS C99 bridge (`joint_states`, `cmd_vel`, odometry).
- **ESP32 Firmware (`aion_build_esp32`):**
  - `aion build esp32 [--chip esp32|esp32c3|esp32c6|esp32s3] [file.aion] [--out <dir>]`
  - Generates ESP-IDF C firmware with pinned FreeRTOS tasks (`vTaskDelayUntil` + `esp_task_wdt`).
  - Hardware `#EXT` manifests in `manifests/`: `aion/esp32-gpio@1.0` (`mode`, `read`, `write`), `aion/esp32-adc@1.0`, `aion/esp32-i2c@1.0`, `aion/esp32-mqtt@1.0`, `aion/esp32-wifi@1.0`.
- **Bare-GPU Embedded UI (`aion_build_embedded`):**
  - `aion build embedded [--width <px>] [--height <px>] [--fullscreen] [--target <triple>] [--stub <path>] [--offline] [file.aion]`
  - Standalone `wgpu` + `taffy` + `Signals` executable without WebView (`AIONBIN1`).

## 4. Benchmarking, Live Telemetry & Deterministic Simulation
- **Native benchmark:** `aion rt bench` reports separate `exec_*` execution time and real OS wakeup `jitter_*` percentiles.
- **Live SHM monitor:** `aion rt monitor` inspects Seqlock shared memory telemetry (`AionRtTelem`) live.
- **Deterministic RT simulation (`aion_sim`):**
  ```json
  {
    "steps": [
      { "rt_step": "#JOB_ctrl", "ticks": 10, "inject_elapsed_us": [120, 600] }
    ],
    "assert": { "rt_ticks": 10, "rt_faults": 0, "rt_overruns": 1, "rt_time_us": 10000 }
  }
  ```
