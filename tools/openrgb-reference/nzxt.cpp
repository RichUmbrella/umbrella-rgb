#include "NZXTHue2Controller.h"
#include <cstdio>
unsigned char g_read_resp[65];
int main(){
  hid_device d;
  printf("# constructor\n");
  g_echo=true;
  NZXTHue2Controller c(&d, "p", 0x2001, "n");
  printf("# 25 LEDs on channel 1\n");
  RGBColor cols[25]; for(int i=0;i<25;i++) cols[i]=ToRGBColor(i, 0x80, 255-i);
  c.SetChannelLEDs(1, cols, 25);
}
