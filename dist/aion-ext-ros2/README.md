# aion-ext-ros2 (`aion/ros2@1.0.0`)

Zero-heap lock-free **ROS 2 / MoveIt 2** `#EXT` bridge plugin for **AION** Hard Real-Time humanoid and manipulator controllers (Jetson Orin, Raspberry Pi, industrial PCs).

## Install

```bash
aion ext install github.com/GrupoEHO/aion-ext-ros2@v1.0.0
```

## Usage in AION (`#JOB:RT`)

```aion
#USE "aion/robotics"
#EXT:ros = "aion/ros2@1.0"

#FN_estop(code:i32) -> void {
  ros.estop()
}

#JOB_ros_rt:RT[hz:500, deadline_us:1000, watchdog_ms:10, on_fault:#FN_estop] {
  let q = ros.sub_joint(0)
  let next_q = #FN_slew_limit(q, 1.0, 2.0, 0.002)
  ros.pub_joint(0, next_q)
}
```

## Build & Link (`linux-rt`)

```bash
aion build rt robot.aion --target linux-rt --out build/rt --generate-only
cc -std=c99 -O2 build/rt/aion_rt_main.c c/aion_ext_ros2.c -lm -lpthread -o robot_ctrl
```
