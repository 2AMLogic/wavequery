`timescale 1ns/1ps
// A narrow SystemVerilog design: a package with an enum and a packed struct,
// an interface, two-state integer types, a generate block and a submodule.
package sv_pkg;
  typedef enum logic [2:0] {
    IDLE = 3'd0, RUN = 3'd1, WAIT = 3'd2, DONE = 3'd3, OOPS = 3'd7
  } state_t;

  typedef struct packed {
    logic [3:0] tag;
    logic [3:0] len;
  } head_t;

  localparam int unsigned LIMIT = 6;
endpackage

interface bus_if;
  logic [7:0] data;
  logic       valid;
  logic       ready;
  logic [7:0] held;
endinterface

module leaf(input logic clk, input logic [7:0] d_in, output logic [7:0] d_out);
  logic [7:0] held;
  always @(posedge clk) held <= d_in;
  assign d_out = held;
endmodule

module top(input logic clk);
  import sv_pkg::*;

  state_t       state;
  head_t        head;
  int unsigned  count;
  int           narrow;
  longint       wide;
  byte          octet;
  bit           flag;
  logic [15:0]  bus;
  logic [3:0]   unknown;

  bus_if the_bus();
  leaf u_leaf(.clk(clk), .d_in(the_bus.data), .d_out(the_bus.held));

  logic [7:0] stage [0:1];
  genvar g;
  generate
    for (g = 0; g < 2; g++) begin : taps
      logic step;
      always @(posedge clk) step <= count[g];
    end
  endgenerate

  always @(posedge clk) begin
    count <= count + 1;
    narrow <= narrow + 3;
    wide  <= wide + 64'h1234;
    octet <= octet + 8'd7;
    flag  <= ~flag;
    bus   <= {count[7:0], narrow[7:0]};
    the_bus.data  <= count[7:0];
    the_bus.valid <= count[0];
    the_bus.ready <= ~count[1];
    head  <= {count[3:0], narrow[3:0]};
    case (state)
      IDLE:   state <= RUN;
      RUN:    state <= count[2] ? WAIT : DONE;
      WAIT:   state <= DONE;
      default: state <= IDLE;
    endcase
  end

  assign unknown = count[0] ? 4'b1x0z : 4'bz01x;
endmodule
