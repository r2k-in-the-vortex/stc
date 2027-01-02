#!/usr/bin/env bash
# DIEWU fixture only. Forward the 0x1000:00 upload to IgH. With the explicit
# --phase4-download flag, repeat only the phase4_probe.c vendor-ID echo on
# this mailbox-less device. Never activate or send process data.
set -euo pipefail
stc=$(realpath "${1:?pass the stc binary and DIEWU engineering.json}")
config=$(realpath "${2:?pass the DIEWU configuration}")
mode=${3:-}
root=$(dirname "$(realpath "$0")")
prefix=${IGH_PREFIX:-/usr/local/etherlab}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir esi
# Synthetic dictionary supplies access/type metadata absent from the SII.
cat >esi/probe.xml <<'EOF'
<EtherCATInfo Version="1.2"><Vendor><Id>#x00000b95</Id><Name>DIEWU</Name></Vendor>
<Descriptions><Devices><Device>
<Type ProductCode="#x00010200" RevisionNo="1">DIEWU</Type><Name>Probe</Name>
<Profile><Dictionary><Objects>
<Object><Index>#x1000</Index><Name>Device type</Name><Type>UDINT</Type><Info><Access>ro</Access></Info></Object>
<Object><Index>#x1018</Index><Name>Probe</Name><SubItem><SubIndex>1</SubIndex><Name>Vendor echo</Name><Type>UDINT</Type><Info><Access>rw</Access></Info></SubItem></Object>
<Object><Index>#x2000</Index><Name>Test only</Name><Type>UDINT</Type><Info><Access>rw</Access></Info></Object>
</Objects></Dictionary></Profile></Device></Devices></Descriptions></EtherCATInfo>
EOF
cat >probe.c <<'EOF'
#include <assert.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <ecrt.h>
extern __typeof__(ecrt_master_sdo_upload) __real_ecrt_master_sdo_upload;
extern __typeof__(ecrt_master_sdo_download) __real_ecrt_master_sdo_download;
int __wrap_ecrt_master_sdo_upload(ec_master_t *m, uint16_t p, uint16_t i,
        uint8_t s, uint8_t *buf, size_t n, size_t *used, uint32_t *abort_code)
{
    assert(m && !p && !s && n >= 4);
    if (i == 0x2000) {
        memcpy(buf, "\x78\x56\x34\x12", 4);
        *used = 4;
        return 0;
    }
    assert(i == 0x1000);
    int rc = __real_ecrt_master_sdo_upload(m, p, i, s, buf, n, used, abort_code);
    fprintf(stderr, "IgH upload p=%u 0x%04x:%02x rc=%d\n", p, i, s, rc);
    assert(rc == -EPROTONOSUPPORT);
    return rc;
}
int __wrap_ecrt_master_sdo_download(ec_master_t *m, uint16_t p, uint16_t i,
        uint8_t s, const uint8_t *buf, size_t n, uint32_t *abort_code)
{
    if (i == 0x1018) {
        ec_slave_info_t info;
        assert(m && !p && s == 1 && n == 4);
        assert(!ecrt_master_get_slave(m, p, &info));
        assert(info.vendor_id == 0xb95 && info.product_code == 0x10200);
        assert(info.revision_number == 1 && !info.sdo_count);
        assert(!memcmp(buf, "\x95\x0b\x00\x00", 4));
        int rc = __real_ecrt_master_sdo_download(m, p, i, s, buf, n, abort_code);
        fprintf(stderr, "IgH download p=0 0x1018:01 95 0b 00 00 rc=%d\n", rc);
        assert(rc == -EPROTONOSUPPORT);
        return rc;
    }
    assert(m && !p && i == 0x2000 && !s && n == 4);
    assert(!memcmp(buf, "\x78\x56\x34\x12", 4));
    fprintf(stderr, "intercepted download 0x2000:00 78 56 34 12\n");
    *abort_code = 0x06010002;
    return -EIO;
}
EOF
export STC_ETHERCAT_LIBRARY="$work/probe.so"
cc -Wall -Wextra -Werror -shared -fPIC -I"$prefix/include" "$root/stc_ec_shim.c" probe.c \
    -Wl,--wrap=ecrt_master_sdo_upload,--wrap=ecrt_master_sdo_download \
    -L"$prefix/lib" -Wl,-rpath,"$prefix/lib" -lethercat -o "$STC_ETHERCAT_LIBRARY"
"$stc" ethercat setup enter --session "$work/session"
sdo() {
    "$stc" ethercat sdo "$@" --config "$config" --esi-dir esi --session "$work/session"
}
expect_failure() {
    local status=0
    sdo "$@" >result 2>&1 || status=$?
    cat result
    test "$status" = 1
}
expect_failure read 0 0x1000 0
grep -q 'IgH upload p=0 0x1000:00 rc=-93' result
grep -q 'STC-E-IO-ETH-036' result
grep -q 'Protocol not supported' result
sdo read 0 0x2000 0 | tee value
grep -q 305419896 value
expect_failure write 0 0x2000 0 305419896
grep -q 'intercepted download' result
grep -q 'STC-E-IO-ETH-031' result
grep -qi 06010002 result
if [[ $mode == --phase4-download ]]; then
    expect_failure write 0 0x1018 1 2965
    grep -q 'IgH download p=0 0x1018:01 95 0b 00 00 rc=-93' result
    grep -q 'STC-E-IO-ETH-036' result
    grep -q 'Protocol not supported' result
fi
"$stc" ethercat setup leave --session "$work/session"
