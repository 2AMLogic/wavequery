-- generate.sh converts this source to Latin-1 before passing it to GHDL.
entity latin is
end entity;

architecture sim of latin is
  type état is (idle, ready);
  signal state : état := idle;
  signal wire : bit := '0';
begin
  state <= ready after 1 ns;
  wire <= '1' after 1 ns, '0' after 2 ns;
end architecture;
