#include "GigabyteRGBFusion2GPUController.h"
#include <cstdio>
int main(){
  i2c_smbus_interface bus;
  RGBFusion2GPUController c(&bus, 0x73, "x");
  fusion2_config z{}; z.speed=2; z.brightness=0x63; z.numberOfColors=0;
  // Static, zones 0..4 with distinct colours like DeviceUpdateLEDs
  RGBColor cols[5]={ToRGBColor(0xFF,0,0),ToRGBColor(0,0xFF,0),ToRGBColor(0,0,0xFF),ToRGBColor(0x11,0x22,0x33),ToRGBColor(0x44,0x55,0x66)};
  printf("# static\n");
  for(int i=0;i<5;i++){ z.colors[0]=cols[i]; c.SetZone(i, 0x01, z); }
  printf("# breathing speed 5 brightness 0x20 (forced max)\n");
  z.speed=5; z.brightness=0x20; z.colors[0]=ToRGBColor(0xFF,0x80,0x00); c.SetZone(0, 0x02, z);
  printf("# color cycle\n");
  z.speed=0; z.brightness=0x40; c.SetZone(1, 0x03, z);
  printf("# gradient\n");
  z.speed=3; z.brightness=0x63; z.colors[0]=ToRGBColor(1,2,3); c.SetZone(2, 0x05, z);
  printf("# color shift 8 colours zone 0\n");
  z.numberOfColors=8; for(int i=0;i<8;i++) z.colors[i]=ToRGBColor(i*16, 255-i*16, i); c.SetZone(0, 0x06, z);
  printf("# tricolor zone 1\n");
  z.numberOfColors=3; c.SetZone(1, 0x0B, z);
  printf("# save\n");
  c.SaveConfig();
}
