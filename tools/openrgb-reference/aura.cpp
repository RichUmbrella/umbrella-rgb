#include "AsusAuraMainboardController.h"
#include <cstdio>
unsigned char g_read_resp[65];
int main(){
  memset(g_read_resp,0,65); g_read_resp[1]=0x30;
  // config table = resp[4..]: [0x02]=1 addressable header, [0x1B]=5 mainboard LEDs, [0x1D]=1 RGB header
  g_read_resp[4+0x02]=1; g_read_resp[4+0x1B]=5; g_read_resp[4+0x1D]=1;
  hid_device d;
  printf("# constructor (firmware, config table, gen1)\n");
  AuraMainboardController c(&d, "p", "n");
  printf("# static red on mainboard channel 0\n");
  c.SetMode(0, 1, 0xFF, 0, 0);
  printf("# breathing green on addressable channel 1\n");
  c.SetMode(1, 2, 0, 0xFF, 0);
  printf("# direct mode + 25 LEDs on channel 1 (addressable, direct channel 0)\n");
  c.SetMode(1, 0xFF, 0,0,0);
  RGBColor cols[25]; for(int i=0;i<25;i++) cols[i]=ToRGBColor(i, 2*i, 255-i);
  c.SetChannelLEDs(1, cols, 25);
  printf("# mainboard direct 5 LEDs (direct channel 4)\n");
  c.SetChannelLEDs(0, cols, 5);
  printf("# commit\n");
  c.SendCommit();
}
