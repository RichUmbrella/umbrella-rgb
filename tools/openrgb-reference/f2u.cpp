#include "GigabyteRGBFusion2USBController.h"
#include <cstdio>
unsigned char g_read_resp[65];
int main(){
  hid_device d;
  printf("# constructor\n");
  RGBFusion2USBController c(&d, "p", "mb", 0x8297);
  printf("# static red on led 0, brightness 255\n");
  uint32_t col = ToRGBColor(0xFF,0x10,0x20);
  c.SetLEDEffect(0, EFFECT_STATIC, 0, 0xFF, false, &col);
  printf("# pulse speed 3 on led 1\n");
  c.SetLEDEffect(1, EFFECT_PULSE, 3, 0x80, false, &col);
  printf("# colour cycle speed 2 all leds\n");
  c.SetLEDEffect(-1, EFFECT_COLORCYCLE, 2, 0xFF, false, &col);
  printf("# apply\n");
  c.ApplyEffect(false);
}
