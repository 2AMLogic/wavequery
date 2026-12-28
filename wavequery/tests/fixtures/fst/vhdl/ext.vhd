-- A VHDL design whose enumerations carry extended identifiers: a type name
-- holding a space, and labels holding spaces and a backslash.
entity ext is
end entity ext;

architecture sim of ext is
  type \state name\ is (idle, \no ack\, ok);
  type state_t is (idle, \no ack\, \a\\b\, \q"uote\);
  signal a : \state name\ := idle;
  signal b : state_t := idle;
begin
  process
  begin
    wait for 1 ns;
    a <= \no ack\; b <= \no ack\; wait for 1 ns;
    a <= ok; b <= \a\\b\; wait for 1 ns;
    wait;
  end process;
end architecture sim;
