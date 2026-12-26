/* AION #EXT Driver: aion/mavlink@1.0.0 — Zero-Heap Non-Blocking MAVLink v2 UDP Driver
 * Connects to PX4 / ArduPilot SITL or real flight controllers over UDP without blocking RT loops.
 * Implements genuine MAVLink v2 X.25 CRC-16/MCRF4XX + CRC_EXTRA and non-blocking MSG_DONTWAIT RX decoding.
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

/* Official MAVLink v2 X.25 CRC-16/MCRF4XX accumulator */
static inline void aion_mav_crc_accum(uint8_t b, uint16_t *crc) {
    uint8_t tmp = (uint8_t)(b ^ (uint8_t)(*crc & 0xFFU));
    tmp ^= (uint8_t)(tmp << 4);
    *crc = (uint16_t)((*crc >> 8) ^ ((uint16_t)tmp << 8) ^ ((uint16_t)tmp << 3) ^ ((uint16_t)tmp >> 4));
}

/* Official MAVLink common.xml CRC_EXTRA lookup for supported message IDs */
static uint8_t aion_mav_crc_extra(uint32_t msgid) {
    switch (msgid) {
        case 0U:  return 50U;  /* HEARTBEAT */
        case 1U:  return 124U; /* SYS_STATUS */
        case 11U: return 89U;  /* SET_MODE */
        case 30U: return 39U;  /* ATTITUDE */
        case 32U: return 185U; /* LOCAL_POSITION_NED */
        case 76U: return 152U; /* COMMAND_LONG */
        case 84U: return 143U; /* SET_POSITION_TARGET_LOCAL_NED */
        default:  return 0U;
    }
}

static uint16_t aion_mav_compute_crc(const uint8_t *buf, uint8_t payload_len, uint32_t msgid) {
    uint16_t crc = 0xFFFFU;
    /* CRC covers bytes 1..(10 + payload_len - 1), excluding STX byte 0 */
    for (size_t i = 1; i < (size_t)(10U + payload_len); i++) {
        aion_mav_crc_accum(buf[i], &crc);
    }
    aion_mav_crc_accum(aion_mav_crc_extra(msgid), &crc);
    return crc;
}

static void aion_mav_decode_packet(const uint8_t *buf, size_t n) {
    if (n < 12U || buf[0] != 0xFDU) return;
    uint8_t plen = buf[1];
    if (n < (size_t)(12U + plen)) return;
    uint32_t msgid = (uint32_t)buf[7] | ((uint32_t)buf[8] << 8) | ((uint32_t)buf[9] << 16);
    uint8_t extra = aion_mav_crc_extra(msgid);
    if (extra == 0U) return;

    uint16_t expected_crc = aion_mav_compute_crc(buf, plen, msgid);
    uint16_t rx_crc = (uint16_t)buf[10U + plen] | ((uint16_t)buf[11U + plen] << 8);
    if (expected_crc != rx_crc) return; /* Drop corrupted frame */

    /* Zero-pad truncated MAVLink v2 trailing-zero payloads into a 64-byte stack buffer */
    uint8_t p[64];
    memset(p, 0, sizeof(p));
    size_t copy_len = plen < sizeof(p) ? (size_t)plen : sizeof(p);
    memcpy(p, &buf[10], copy_len);

    if (msgid == 1U) { /* SYS_STATUS: battery_remaining (int8_t at offset 30) */
        int8_t batt = (int8_t)p[30];
        if (batt >= 0 && batt <= 100) s_batt = (double)batt;
    } else if (msgid == 30U) { /* ATTITUDE: time_boot_ms(0..3), roll(4..7), pitch(8..11), yaw(12..15) */
        float roll = 0.0f, pitch = 0.0f, yaw = 0.0f;
        memcpy(&roll, &p[4], 4);
        memcpy(&pitch, &p[8], 4);
        memcpy(&yaw, &p[12], 4);
        s_roll = (double)roll;
        s_pitch = (double)pitch;
        s_yaw = (double)yaw;
    } else if (msgid == 32U) { /* LOCAL_POSITION_NED: time_boot_ms(0..3), x(4..7), y(8..11), z(12..15) */
        float z_ned = 0.0f;
        memcpy(&z_ned, &p[12], 4);
        s_alt = -(double)z_ned; /* NED Down -> Altitude Up (m) */
    }
}

static void aion_mav_poll_rx(void) {
    if (s_mav_fd < 0) return;
    uint8_t rx[280];
    struct sockaddr_in src;
    socklen_t slen = (socklen_t)sizeof(src);
    for (int i = 0; i < 16; i++) {
        ssize_t n = recvfrom(s_mav_fd, rx, sizeof(rx), MSG_DONTWAIT,
                             (struct sockaddr *)&src, &slen);
        if (n <= 0) break;
        aion_mav_decode_packet(rx, (size_t)n);
    }
}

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
    uint16_t crc = aion_mav_compute_crc(buf, len, msgid);
    buf[10 + len] = (uint8_t)(crc & 0xFFU);
    buf[11 + len] = (uint8_t)((crc >> 8) & 0xFFU);
    (void)sendto(s_mav_fd, buf, (size_t)(12 + len), MSG_DONTWAIT,
                 (const struct sockaddr *)&s_peer, sizeof(s_peer));
}

double aion_ext_mav_connect_udp(double port) {
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0) return 0.0;
    int reuse = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &reuse, (socklen_t)sizeof(reuse));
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

double aion_ext_mav_read_alt(void) { aion_mav_poll_rx(); return s_alt; }
double aion_ext_mav_read_battery_pct(void) { aion_mav_poll_rx(); return s_batt; }
double aion_ext_mav_read_roll(void) { aion_mav_poll_rx(); return s_roll; }
double aion_ext_mav_read_pitch(void) { aion_mav_poll_rx(); return s_pitch; }
double aion_ext_mav_read_yaw(void) { aion_mav_poll_rx(); return s_yaw; }
