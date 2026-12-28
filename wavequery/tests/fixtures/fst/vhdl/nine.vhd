library ieee;
use ieee.std_logic_1164.all;

-- A VHDL design whose signals take every value of std_logic in turn, a
-- vector holding all nine at once, and a user enumeration.
entity nine is
end entity nine;

architecture sim of nine is
  type color is (red, green, blue);
  signal s    : std_logic := 'U';
  signal v    : std_logic_vector(8 downto 0) := (others => 'U');
  signal c    : color := red;
  signal n    : natural := 0;
begin
  process
  begin
    s <= 'U'; v <= (others => 'U'); wait for 1 ns;
    s <= 'X'; wait for 1 ns;
    s <= '0'; wait for 1 ns;
    s <= '1'; wait for 1 ns;
    s <= 'Z'; wait for 1 ns;
    s <= 'W'; wait for 1 ns;
    s <= 'L'; wait for 1 ns;
    s <= 'H'; wait for 1 ns;
    s <= '-'; v <= "UX01ZWLH-"; c <= green; n <= 2; wait for 1 ns;
    v <= "HLWZ10XU-"; c <= blue; n <= 3; wait for 1 ns;
    wait;
  end process;
end architecture sim;
