#include "GigabyteRGBFusion2BlackwellGPUController.h"
#include <cstdio>
int main(){
  i2c_smbus_interface bus;
  RGBFusion2BlackwellGPUController c(&bus, 0x75, "x", RGB_FUSION2_BLACKWELL_GPU_GAMING_LAYOUT);
  fusion2_config z{}; z.speed=3; z.brightness=10; z.numberOfColors=0;
  RGBColor cols[4]={ToRGBColor(0xFF,0,0),ToRGBColor(0,0xFF,0),ToRGBColor(0,0,0xFF),ToRGBColor(0x11,0x22,0x33)};
  printf("# static gaming layout: 6 hw zones, zones 4,5 reuse last colour\n");
  for(int i=0;i<6;i++){ z.colors[0]=cols[i<4?i:3]; c.SetZone(i, RGB_FUSION2_BLACKWELL_GPU_MODE_STATIC, z); }
  printf("# direct zone 0\n");
  z.colors[0]=ToRGBColor(1,2,3); c.SetZone(0, RGB_FUSION2_BLACKWELL_GPU_MODE_DIRECT, z);
  printf("# breathing zone 1 brightness forced\n");
  z.brightness=1; z.speed=6; z.colors[0]=ToRGBColor(0xAA,0xBB,0xCC); c.SetZone(1, RGB_FUSION2_BLACKWELL_GPU_MODE_BREATHING, z);
  printf("# color shift 3 colours zone 2\n");
  z.brightness=5; z.speed=1; z.numberOfColors=3; z.colors[0]=ToRGBColor(1,1,1); z.colors[1]=ToRGBColor(2,2,2); z.colors[2]=ToRGBColor(3,3,3);
  c.SetZone(2, RGB_FUSION2_BLACKWELL_GPU_MODE_COLOR_SHIFT, z);
  printf("# save\n");
  c.SaveConfig();
}
