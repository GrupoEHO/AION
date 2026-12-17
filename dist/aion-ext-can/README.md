# aion-ext-can (`aion/can@1.0.0`)

Hardware-agnostic **SocketCAN / CAN-FD / CANopen (CiA 402)** `#EXT` plugin for **AION** Hard Real-Time robotics controllers (humanoids, SCARA, PUMA, Delta, and 6-DOF cobots).

## Install

```bash
aion ext install github.com/GrupoEHO/aion-ext-can@v1.0.0
```

## Usage in AION (`#JOB:RT`)

```aion
#USE "aion/robotics"
#EXT:can = "aion/can@1.0"

#FN_estop(code:i32) -> void {
  can.estop_all()
}

#JOB_arm_ctrl:RT[hz:1000, deadline_us:500, watchdog_ms:5, core:1, priority:85, on_fault:#FN_estop] {
  let pos = can.read_pos(1) ? ERR(1, "rx_timeout")
  let pid = #FN_pid_step(1.57, pos, 15.0, 1.0, 0.05, 0.001, 0.0, 0.0, -30.0, 30.0)
  can.set_torque(1, pid.output)
}
```

## Build & Link (`linux-rt`)

```bash
aion build rt arm.aion --target linux-rt --out build/rt --generate-only
cc -std=c99 -O2 build/rt/aion_rt_main.c c/aion_ext_can.c -lm -lpthread -o arm_ctrl
```
