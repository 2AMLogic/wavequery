// The stimulus for the Verilator builds: a free-running clock, dumped at
// every half period. Build with --trace for VCD or --trace-fst for FST.
#include "Vtop.h"
#include "verilated.h"
#if VM_TRACE_FST
#include "Vtop___024root.h"
#include "verilated_fst_c.h"
using Trace = VerilatedFstC;
#elif VM_TRACE
#include "Vtop___024root.h"
#include "verilated_vcd_c.h"
using Trace = VerilatedVcdC;
#endif
#include <cstdio>
int main(int argc, char** argv) {
    Verilated::commandArgs(argc, argv);
    Vtop* top = new Vtop;
    Verilated::traceEverOn(true);
    Trace* trace = new Trace;
    top->trace(trace, 99);
#if VM_TRACE_FST
    trace->open("verilator_sv.fst");
#else
    trace->open("verilator_sv.vcd");
#endif
    top->clk = 0;
    for (int tick = 1; tick <= 40; tick++) {
        top->clk = !top->clk;
        top->eval();
        trace->dump(tick * 5);
    }
    top->final();
    trace->close();
    delete top;
    return 0;
}
