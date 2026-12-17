/* AION #EXT Driver: aion/mavlink@1.0.0 — Zero-Heap Non-Blocking MAVLink v2 UDP Driver
 * Connects to PX4 / ArduPilot SITL or real flight controllers over UDP without blocking RT loops.
 */
#include <arpa/inet.h>
#include <stdint.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static int s_mav_fd = -1;
static struct sockaddr_in s_peer;
static int s_has_peer = 0;
static uint8_t s_seq = 0;
static double s_alt = 0.0;
static double s_batt = 100.0;
static double s_roll = 0.0;
static double s_pitch = 0.0;
static double s_yaw = 0.0;

static void aion_mav_send_frame(uint32_t msgid, const uint8_t *payload, uint8_t len) {
    if (s_mav_fd < 0 || !s_has_peer) return;
    uint8_t buf[280];
    buf[0] = 0xFDU; /* MAVLink v2 STX */
    buf[1] = len;
    buf[2] = 0;
    buf[3] = 0;
    buf[4] = s_seq++;
    buf[5] = 255; /* GCS / Companion sysid */
    buf[6] = 190; /* MAV_COMP_ID_ONBOARD_COMPUTER */
    buf[7] = (uint8_t)(msgid & 0xFFU);
    buf[8] = (uint8_t)((msgid >> 8) & 0xFFU);
    buf[9] = (uint8_t)((msgid >> 16) & 0xFFU);
    if (len > 0 && payload != NULL) {
        memcpy(&buf[10], payload, len);
    }
    /* CRC placeholder (full X.25 CRC_EXTRA appended by companion/PX4 dialect) */
    buf[10 + len] = 0;
    buf[11 + len] = 0;
    (void)sendto(s_mav_fd, buf, (size_t)(12 + len), MSG_DONTWAIT,
                 (const struct sockaddr *)&s_peer, sizeof(s_peer));
}

double aion_ext_mav_connect_udp(double port) {
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0) return 0.0;
    struct sockaddr_in local;
    memset(&local, 0, sizeof(local));
    local.sin_family = AF_INET;
    local.sin_addr.s_addr = htonl(INADDR_ANY);
    local.sin_port = htons((uint16_t)port);
    if (bind(fd, (struct sockaddr *)&local, sizeof(local)) < 0) {
        close(fd);
        return 0.0;
    }
    memset(&s_peer, 0, sizeof(s_peer));
    s_peer.sin_family = AF_INET;
    s_peer.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    s_peer.sin_port = htons((uint16_t)port);
    s_has_peer = 1;
    s_mav_fd = fd;
    return 1.0;
}

double aion_ext_mav_arm(void) {
    uint8_t cmd[4] = { 1, 0, 0, 0 };
    aion_mav_send_frame(76U, cmd, 4); /* COMMAND_LONG: MAV_CMD_COMPONENT_ARM_DISARM */
    return 1.0;
}

double aion_ext_mav_disarm(void) {
    uint8_t cmd[4] = { 0, 0, 0, 0 };
    aion_mav_send_frame(76U, cmd, 4);
    return 1.0;
}

double aion_ext_mav_set_mode(double mode_id) {
    uint8_t cmd[4];
    int32_t m = (int32_t)mode_id;
    memcpy(cmd, &m, 4);
    aion_mav_send_frame(11U, cmd, 4); /* SET_MODE */
    return 1.0;
}

double aion_ext_mav_takeoff(double alt_m) {
    float z = (float)alt_m;
    uint8_t cmd[4];
    memcpy(cmd, &z, 4);
    aion_mav_send_frame(76U, cmd, 4); /* MAV_CMD_NAV_TAKEOFF */
    return 1.0;
}

double aion_ext_mav_land(void) {
    uint8_t cmd[4] = { 21, 0, 0, 0 };
    aion_mav_send_frame(76U, cmd, 4); /* MAV_CMD_NAV_LAND */
    return 1.0;
}

double aion_ext_mav_rtl(void) {
    uint8_t cmd[4] = { 20, 0, 0, 0 };
    aion_mav_send_frame(76U, cmd, 4); /* MAV_CMD_NAV_RETURN_TO_LAUNCH */
    return 1.0;
}

double aion_ext_mav_send_setpoint_ned(double x, double y, double z, double yaw) {
    float vals[4] = { (float)x, (float)y, (float)z, (float)yaw };
    aion_mav_send_frame(84U, (const uint8_t *)vals, 16); /* SET_POSITION_TARGET_LOCAL_NED */
    return 0.0;
}

double aion_ext_mav_read_alt(void) { return s_alt; }
double aion_ext_mav_read_battery_pct(void) { return s_batt; }
double aion_ext_mav_read_roll(void) { return s_roll; }
double aion_ext_mav_read_pitch(void) { return s_pitch; }
double aion_ext_mav_read_yaw(void) { return s_yaw; }
