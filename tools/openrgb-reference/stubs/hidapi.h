#pragma once
#include <cstring>
#include <cstddef>
#include <cwchar>
#include "rec.h"
typedef struct hid_device_ { int x; } hid_device;
inline unsigned char g_last[2];
inline bool g_echo=false;
inline int hid_write(hid_device*, const unsigned char* d, size_t n){ rec("HIDW", 0, d, n); g_last[0]=d[0]; g_last[1]=n>1?d[1]:0; return (int)n; }
inline int hid_send_feature_report(hid_device*, const unsigned char* d, size_t n){ rec("HIDF", 0, d, n); return (int)n; }
inline int hid_get_feature_report(hid_device*, unsigned char* d, size_t n){ unsigned char id=d[0]; memset(d,0,n); d[0]=id; return (int)n; }
inline int hid_read_timeout(hid_device*, unsigned char* d, size_t n, int){ memset(d,0,n); if(g_echo){ d[0]=g_last[0]+1; d[1]=g_last[1]; } return (int)n; }
extern unsigned char g_read_resp[65];
inline int hid_read(hid_device*, unsigned char* d, size_t n){ if(g_echo){ memset(d,0,n); d[0]=g_last[0]+1; d[1]=g_last[1]; return (int)n; } memcpy(d,g_read_resp,n<65?n:65); return (int)n; }
inline int hid_set_nonblocking(hid_device*, int){ return 0; }
inline void hid_close(hid_device*){}
inline const wchar_t* hid_error(hid_device*){ return L""; }
inline int hid_get_manufacturer_string(hid_device*, wchar_t* s, size_t){ s[0]=0; return 0; }
inline int hid_get_product_string(hid_device*, wchar_t* s, size_t){ s[0]=0; return 0; }
inline int hid_get_serial_number_string(hid_device*, wchar_t* s, size_t){ s[0]=0; return 0; }
inline int hid_get_indexed_string(hid_device*, int, wchar_t* s, size_t){ s[0]=0; return 0; }
