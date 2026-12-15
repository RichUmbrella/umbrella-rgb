#pragma once
#include <cstring>
#include <cstdint>
#include "rec.h"
typedef uint8_t u8; typedef uint16_t u16; typedef int32_t s32;
#define I2C_SMBUS_READ 1
#define I2C_SMBUS_WRITE 0
class i2c_smbus_interface {
public:
  struct { char device_name[512]; int pci_vendor; int pci_device; } info;
  i2c_smbus_interface(){ strcpy(info.device_name,"stub"); info.pci_vendor=0; }
  s32 i2c_write_block(u8 a, int size, u8* d){ rec("I2CW", a, d, size); return 0; }
  s32 i2c_read_block(u8 a, int* size, u8* d){ memset(d,0,*size); return 0; }
  s32 i2c_smbus_write_byte_data(u8 a, u8 c, u8 v){ u8 b[2]={c,v}; rec("SMBB", a, b, 2); return 0; }
  s32 i2c_smbus_write_word_data(u8 a, u8 c, u16 v){ u8 b[3]={c,(u8)(v&0xFF),(u8)(v>>8)}; rec("SMBW", a, b, 3); return 0; }
  s32 i2c_smbus_write_block_data(u8 a, u8 c, u8 n, u8* d){ u8 b[40]; b[0]=c; memcpy(b+1,d,n); rec("SMBK", a, b, n+1); return 0; }
  s32 i2c_smbus_read_byte_data(u8, u8){ return 0; }
  s32 i2c_smbus_read_byte(u8){ return 0; }
  s32 i2c_smbus_write_quick(u8, u8){ return 0; }
};
