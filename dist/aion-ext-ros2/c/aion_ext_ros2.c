/* AION #EXT Driver: aion/ros2@1.0.0 — Zero-Heap Lock-Free ROS 2 / MoveIt 2 RT Bridge
 * Maintains fixed-size joint/odometry slots for deterministic `#JOB:RT` loops.
 * Replace or link with `rclc` / DDS transport for production ROS 2 Humble/Jazzy nodes.
 */
#include <stdint.h>

#define AION_ROS2_MAX_JOINTS 32

static int32_t s_ros2_domain = 0;
static double s_joint_cmd[AION_ROS2_MAX_JOINTS];
static double s_joint_meas[AION_ROS2_MAX_JOINTS];
static double s_cmd_vx = 0.0;
static double s_cmd_vy = 0.0;
static double s_cmd_wz = 0.0;
static double s_odom_x = 0.0;
static double s_odom_y = 0.0;
static double s_odom_yaw = 0.0;

double aion_ext_ros_init(double domain_id) {
    s_ros2_domain = (int32_t)domain_id;
    (void)s_ros2_domain;
    return 1.0;
}

double aion_ext_ros_pub_joint(double axis, double pos_rad) {
    int idx = (int)axis;
    if (idx >= 0 && idx < AION_ROS2_MAX_JOINTS) {
        s_joint_cmd[idx] = pos_rad;
    }
    return 0.0;
}

double aion_ext_ros_pub_cmd_vel(double vx, double vy, double wz) {
    s_cmd_vx = vx;
    s_cmd_vy = vy;
    s_cmd_wz = wz;
    (void)s_cmd_vx;
    (void)s_cmd_vy;
    (void)s_cmd_wz;
    return 0.0;
}

double aion_ext_ros_sub_joint(double axis) {
    int idx = (int)axis;
    return (idx >= 0 && idx < AION_ROS2_MAX_JOINTS) ? s_joint_meas[idx] : 0.0;
}

double aion_ext_ros_sub_odom_x(void) { return s_odom_x; }
double aion_ext_ros_sub_odom_y(void) { return s_odom_y; }
double aion_ext_ros_sub_odom_yaw(void) { return s_odom_yaw; }

double aion_ext_ros_spin_once(double timeout_us) {
#ifdef AION_ROS2_RCLC
    /* Hook for Micro-ROS / rclc_executor_spin_some(&executor, RCL_US_TO_NS((uint64_t)timeout_us)) */
    (void)timeout_us;
    return 1.0;
#else
    (void)timeout_us;
    return 0.0;
#endif
}

double aion_ext_ros_estop(void) {
    s_cmd_vx = 0.0;
    s_cmd_vy = 0.0;
    s_cmd_wz = 0.0;
    return 0.0;
}
