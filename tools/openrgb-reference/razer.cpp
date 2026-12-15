#define private public
#define protected public
#include "RazerController.h"
#include "RazerDevices.h"
#undef private
#undef protected
#include <cstdio>
#include <new>
unsigned char g_read_resp[65];
const unsigned int RAZER_NUM_DEVICES = 0; const razer_device** device_list = nullptr;
static void dump(const char* t, razer_report& r){ unsigned char* p=(unsigned char*)&r; r.crc = 0; 
  printf("# %s\n", t); }
int main(){
  alignas(RazerController) unsigned char mem[sizeof(RazerController)];
  RazerController* c = (RazerController*)mem; memset(mem,0,sizeof(mem));
  c->report_index = 0; c->dev_transaction_id = 0x3F;
  razer_report r;
  #define SHOW(t, expr) r = expr; r.crc = c->razer_calculate_crc(&r); printf("# %s\n", t); rec("RZR", 0, (unsigned char*)&r, sizeof(r));
  SHOW("static extended matrix, backlight, red", c->razer_create_mode_static_extended_matrix_report(0x01, 0x05, 0xFF, 0x00, 0x00));
  SHOW("spectrum cycle extended", c->razer_create_mode_spectrum_cycle_extended_matrix_report(0x01, 0x05));
  SHOW("custom mode extended", c->razer_create_mode_custom_extended_matrix_report());
  SHOW("brightness extended 0x80", c->razer_create_brightness_extended_matrix_report(0x01, 0x05, 0x80));
  unsigned char rgb[9]={1,2,3,4,5,6,7,8,9};
  SHOW("custom frame row 2 cols 0..2", c->razer_create_custom_frame_extended_matrix_report(2, 0, 2, rgb));
  c->dev_transaction_id = 0x1F;
  SHOW("custom frame linear 0..2 (tid 1F)", c->razer_create_custom_frame_linear_report(0, 2, rgb));
}
