#include "CorsairLightingNodeController.h"
#include <cstdio>
#include <unistd.h>
unsigned char g_read_resp[65];
int main(){
  hid_device d;
  CorsairLightingNodeController c(&d, "p", "n");
  fflush(stdout);
  printf("# 3 LEDs channel 1\n");
  RGBColor cols[3]={ToRGBColor(0x10,0x20,0x30),ToRGBColor(0x40,0x50,0x60),ToRGBColor(0x70,0x80,0x90)};
  c.SetChannelLEDs(1, cols, 3);
  fflush(stdout); _exit(0);
}
