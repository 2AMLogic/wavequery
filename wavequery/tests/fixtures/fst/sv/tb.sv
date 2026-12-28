// The stimulus: a free-running clock. `vvp sim.vvp` writes icarus_sv.vcd and
// `vvp sim.vvp -fst` writes icarus_sv.fst from the same compiled design.
`timescale 1ns/1ps
module tb;
  logic clk = 0;
  top dut(.clk(clk));
  always #5 clk = ~clk;
  initial begin
    $dumpfile("icarus_sv");
    $dumpvars(0, tb);
    #200 $finish;
  end
endmodule
