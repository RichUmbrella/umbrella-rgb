#pragma once
#include <string>
struct StringUtils { static std::string wstring_to_string(const std::wstring&){ return ""; } static const char* wchar_to_char(const wchar_t*){ return ""; } };
