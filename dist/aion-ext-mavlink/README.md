# aion-ext-mavlink (`aion/mavlink@1.0.0`)

Zero-heap non-blocking **MAVLink v2 UDP** `#EXT` plugin for **AION** Hard Real-Time drone & UAV controllers (PX4 / ArduPilot SITL and real flight controllers).

## Install

```bash
aion ext install github.com/GrupoEHO/aion-ext-mavlink@v1.0.0
```

## Usage in AION (`#JOB:RT`)

```aion
#USE "aion/robotics"
#EXT:mav = "aion/mavlink@1.0"

#FN_failsafe(code:i32) -> void {
  mav.rtl()
}

#JOB_drone_rt:RT[hz:200, deadline_us:2000, watchdog_ms:20, on_fault:#FN_failsafe] {
  let alt = mav.read_alt()
  let safe = #FN_in_geofence(10.0, 5.0, alt, 100.0, 50.0)
  if safe {
    mav.send_setpoint_ned(10.0, 5.0, -15.0, 0.0)
  } else {
    mav.rtl()
  }
}
```

## Build & Link (`linux-rt`)

```bash
aion build rt drone.aion --target linux-rt --out build/rt --generate-only
cc -std=c99 -O2 build/rt/aion_rt_main.c c/aion_ext_mavlink.c -lm -lpthread -o drone_ctrl
```
