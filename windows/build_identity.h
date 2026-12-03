#pragma once
#ifndef TINGZI_SOURCE_SHA
#error TINGZI_SOURCE_SHA must identify the build checkout
#endif
extern "C" __declspec(dllexport) const char TingziBuildSource[] = TINGZI_SOURCE_SHA;
