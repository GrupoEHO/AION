/* AION #EXT Driver: aion/can@1.0.0 — Zero-Heap SocketCAN / CANopen (CiA 402) RT Driver
 * Link alongside generated `aion_rt_main.c` on Linux PREEMPT_RT (Jetson / RPi / IPC).
 * Uses non-blocking SocketCAN (`MSG_DONTWAIT`) so RT loops never block.
 */
#include <stdint.h>
#include <string.h>

#ifdef __linux__
#include <fcntl.h>
#include <net/if.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <unistd.h>
#include <linux/can.h>
#include <linux/can/raw.h>
#endif

#define AION_CAN_MAX_NODES 32

#ifdef __linux__
static int s_can_fd = -1;
#endif
static double s_pos[AION_CAN_MAX_NODES];
static double s_vel[AION_CAN_MAX_NODES];
static double s_trq[AION_CAN_MAX_NODES];
static uint16_t s_statusword[AION_CAN_MAX_NODES];

static void aion_can_poll_rx(void) {
#ifdef __linux__
    if (s_can_fd < 0) return;
    struct can_frame frame;
    while (recv(s_can_fd, &frame, sizeof(frame), MSG_DONTWAIT) == (ssize_t)sizeof(frame)) {
        uint32_t cob = frame.can_id & 0x780U;
        uint32_t nid = frame.can_id & 0x7FU;
        if (nid < AION_CAN_MAX_NODES && frame.can_dlc >= 8) {
            int32_t v0 = 0, v1 = 0;
            memcpy(&v0, &frame.data[0], 4);
            memcpy(&v1, &frame.data[4], 4);
            if (cob == 0x180U) { /* TPDO1: position (mrad) + velocity (mrad/s) */
                s_pos[nid] = (double)v0 * 0.001;
                s_vel[nid] = (double)v1 * 0.001;
            } else if (cob == 0x280U) { /* TPDO2: torque (mNm) + CiA 402 statusword */
                s_trq[nid] = (double)v0 * 0.001;
                s_statusword[nid] = (uint16_t)(v1 & 0xFFFF);
            }
        }
    }
#endif
}

static void aion_can_send_rpdo(int32_t node_id, uint32_t cob_base, double val) {
#ifdef __linux__
    if (s_can_fd < 0 || node_id < 0 || node_id >= AION_CAN_MAX_NODES) return;
    struct can_frame frame;
    memset(&frame, 0, sizeof(frame));
    frame.can_id = cob_base | (uint32_t)node_id;
    frame.can_dlc = 4;
    int32_t fixed = (int32_t)(val * 1000.0);
    memcpy(&frame.data[0], &fixed, 4);
    (void)send(s_can_fd, &frame, sizeof(frame), MSG_DONTWAIT);
#else
    (void)node_id;
    (void)cob_base;
    (void)val;
#endif
}

double aion_ext_can_open(double iface_id, double bitrate) {
    (void)bitrate;
#ifdef __linux__
    int fd = socket(PF_CAN, SOCK_RAW, CAN_RAW);
    if (fd < 0) return -1.0;
    struct ifreq ifr;
    memset(&ifr, 0, sizeof(ifr));
    int idx = (int)iface_id;
    ifr.ifr_name[0] = 'c';
    ifr.ifr_name[1] = 'a';
    ifr.ifr_name[2] = 'n';
    ifr.ifr_name[3] = (char)('0' + (idx % 10));
    ifr.ifr_name[4] = '\0';
    if (ioctl(fd, SIOCGIFINDEX, &ifr) < 0) {
        close(fd);
        return -1.0;
    }
    struct sockaddr_can addr;
    memset(&addr, 0, sizeof(addr));
    addr.can_family = AF_CAN;
    addr.can_ifindex = ifr.ifr_ifindex;
    if (bind(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        close(fd);
        return -1.0;
    }
    s_can_fd = fd;
    return (double)fd;
#else
    (void)iface_id;
    return 0.0;
#endif
}

double aion_ext_can_read_pos(double node_id) {
    aion_can_poll_rx();
    int idx = (int)node_id;
    return (idx >= 0 && idx < AION_CAN_MAX_NODES) ? s_pos[idx] : 0.0;
}

double aion_ext_can_read_vel(double node_id) {
    aion_can_poll_rx();
    int idx = (int)node_id;
    return (idx >= 0 && idx < AION_CAN_MAX_NODES) ? s_vel[idx] : 0.0;
}

double aion_ext_can_read_torque(double node_id) {
    aion_can_poll_rx();
    int idx = (int)node_id;
    return (idx >= 0 && idx < AION_CAN_MAX_NODES) ? s_trq[idx] : 0.0;
}

double aion_ext_can_set_pos(double node_id, double rad) {
    aion_can_send_rpdo((int32_t)node_id, 0x200U, rad);
    return 0.0;
}

double aion_ext_can_set_vel(double node_id, double rad_s) {
    aion_can_send_rpdo((int32_t)node_id, 0x300U, rad_s);
    return 0.0;
}

static void aion_can_send_controlword(int32_t node_id, uint16_t cw) {
#ifdef __linux__
    if (s_can_fd < 0 || node_id < 0 || node_id >= AION_CAN_MAX_NODES) return;
    struct can_frame frame;
    memset(&frame, 0, sizeof(frame));
    frame.can_id = 0x200U | (uint32_t)node_id;
    frame.can_dlc = 2;
    frame.data[0] = (uint8_t)(cw & 0xFFU);
    frame.data[1] = (uint8_t)((cw >> 8) & 0xFFU);
    (void)send(s_can_fd, &frame, sizeof(frame), MSG_DONTWAIT);
#else
    (void)node_id;
    (void)cw;
#endif
}

double aion_ext_can_enable_drive(double node_id) {
    int32_t nid = (int32_t)node_id;
    aion_can_poll_rx();
    if (nid < 0 || nid >= AION_CAN_MAX_NODES) return 0.0;
    uint16_t sw = s_statusword[nid];
    /* CiA 402 Power Drive System State Machine:
     *   Fault (bit 3 = 0x0008)          -> Fault Reset (0x0080)
     *   Switch On Disabled (0x0040)     -> Shutdown (0x0006) -> Ready to Switch On (0x0021)
     *   Ready to Switch On (0x0021)     -> Switch On (0x0007) -> Switched On (0x0023)
     *   Switched On (0x0023)            -> Enable Operation (0x000F) -> Operation Enabled (0x0027)
     */
    if (sw & 0x0008U) {
        aion_can_send_controlword(nid, 0x0080U);
        s_statusword[nid] = (uint16_t)((sw & ~0x0008U) | 0x0040U);
        return 0.0;
    }
    uint16_t state = (uint16_t)(sw & 0x006FU);
    if (state == 0x0027U) {
        aion_can_send_controlword(nid, 0x000FU);
        return 1.0; /* Operation Enabled */
    }
    if (state == 0x0023U) {
        aion_can_send_controlword(nid, 0x000FU);
        s_statusword[nid] = 0x0027U;
        return 1.0;
    }
    if (state == 0x0021U) {
        aion_can_send_controlword(nid, 0x0007U);
        s_statusword[nid] = 0x0023U;
        return 0.0;
    }
    /* Not Ready / Switch On Disabled -> Shutdown (0x0006) */
    aion_can_send_controlword(nid, 0x0006U);
    s_statusword[nid] = 0x0021U;
    return 0.0;
}

double aion_ext_can_fault_reset(double node_id) {
    int32_t nid = (int32_t)node_id;
    /* CiA 402 Fault Reset (bit 7 = 0x0080) */
    aion_can_send_controlword(nid, 0x0080U);
    if (nid >= 0 && nid < AION_CAN_MAX_NODES) {
        s_statusword[nid] &= (uint16_t)~0x0008U;
    }
    return 1.0;
}

double aion_ext_can_send_heartbeat(double state) {
#ifdef __linux__
    if (s_can_fd < 0) return 0.0;
    struct can_frame frame;
    memset(&frame, 0, sizeof(frame));
    frame.can_id = 0x701U; /* NMT Heartbeat producer */
    frame.can_dlc = 1;
    frame.data[0] = (uint8_t)((int)state & 0x7F);
    (void)send(s_can_fd, &frame, sizeof(frame), MSG_DONTWAIT);
#else
    (void)state;
#endif
    return 0.0;
}

double aion_ext_can_read_statusword(double node_id) {
    aion_can_poll_rx();
    int idx = (int)node_id;
    return (idx >= 0 && idx < AION_CAN_MAX_NODES) ? (double)s_statusword[idx] : 0.0;
}

double aion_ext_can_set_torque(double node_id, double nm) {
    aion_can_send_rpdo((int32_t)node_id, 0x400U, nm);
    return 0.0;
}

double aion_ext_can_estop_all(void) {
    for (int i = 0; i < AION_CAN_MAX_NODES; ++i) {
        aion_can_send_rpdo(i, 0x400U, 0.0);
    }
    return 0.0;
}
